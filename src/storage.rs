//! Camada de disco: cada arquivo do torrent aponta para um caminho qualquer,
//! abre só quando usado e só é criado quando chega a primeira parte.
use std::{
    any::TypeId,
    collections::HashMap,
    fs::{File, OpenOptions},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use anyhow::{Context, Result, bail};
use librqbit::{
    ManagedTorrentShared, TorrentMetadata,
    storage::{
        BoxStorageFactory, StorageFactory, StorageFactoryExt, TorrentStorage,
        filesystem::FilesystemStorageFactory,
    },
};
use parking_lot::{Mutex, RwLock};

/// Caminhos de um torrent. Mudar os caminhos obriga a reabrir os arquivos.
#[derive(Default)]
pub struct Layout {
    paths: RwLock<Vec<PathBuf>>,
    generation: AtomicU64,
}

impl Layout {
    pub fn set(&self, paths: Vec<PathBuf>) {
        *self.paths.write() = paths;
        self.generation.fetch_add(1, Ordering::SeqCst);
    }
}

#[derive(Default, Clone)]
pub struct Layouts(Arc<RwLock<HashMap<String, Arc<Layout>>>>);

impl Layouts {
    pub fn set(&self, hash: &str, paths: Vec<PathBuf>) {
        self.0.write().entry(hash.to_owned()).or_default().set(paths);
    }
    pub fn remove(&self, hash: &str) {
        self.0.write().remove(hash);
    }
}

#[derive(Clone)]
pub struct Factory(pub Layouts);

impl StorageFactory for Factory {
    type Storage = Storage;

    fn create(&self, shared: &ManagedTorrentShared, meta: &TorrentMetadata) -> Result<Storage> {
        let hash = shared.info_hash.as_string();
        let layout = self.0.0.read().get(&hash).cloned().context("torrent sem caminhos definidos")?;
        if layout.paths.read().len() != meta.file_infos.len() {
            bail!("a lista de arquivos não corresponde ao torrent");
        }
        Ok(Storage::new(layout, meta.file_infos.iter().map(|f| f.len).collect()))
    }

    // O librqbit só guarda o progresso (retomada rápida) para armazenamento em arquivos
    // comuns, que é o caso deste.
    fn is_type_id(&self, id: TypeId) -> bool {
        id == TypeId::of::<FilesystemStorageFactory>() || id == TypeId::of::<Self>()
    }

    fn clone_box(&self) -> BoxStorageFactory {
        self.clone().boxed()
    }
}

#[derive(Default)]
struct Slot {
    generation: u64,
    file: Option<Arc<File>>,
    writable: bool,
}

pub struct Storage {
    layout: Arc<Layout>,
    lens: Arc<Vec<u64>>,
    slots: Mutex<Option<Vec<Slot>>>, // None depois de take()
}

impl Storage {
    fn new(layout: Arc<Layout>, lens: Vec<u64>) -> Self {
        let slots = lens.iter().map(|_| Slot::default()).collect();
        Self { layout, lens: Arc::new(lens), slots: Mutex::new(Some(slots)) }
    }

    fn open(&self, id: usize, write: bool) -> Result<Arc<File>> {
        let mut guard = self.slots.lock();
        let slot = guard.as_mut().context("torrent parado")?.get_mut(id).context("arquivo inexistente")?;
        let paths = self.layout.paths.read();
        let generation = self.layout.generation.load(Ordering::SeqCst);
        if slot.generation == generation && (slot.writable || !write)
            && let Some(f) = &slot.file
        {
            return Ok(f.clone());
        }
        let path = paths.get(id).context("arquivo inexistente")?;
        let ctx = || format!("não consegui abrir {}", path.display());
        let file = if write {
            std::fs::create_dir_all(path.parent().context("caminho inválido")?).with_context(ctx)?;
            let f = OpenOptions::new().create(true).truncate(false).read(true).write(true)
                .open(path).with_context(ctx)?;
            if f.metadata()?.len() == 0 {
                mark_sparse(&f);
            }
            f
        } else {
            File::open(path).with_context(ctx)?
        };
        let file = Arc::new(file);
        *slot = Slot { generation, file: Some(file.clone()), writable: write };
        Ok(file)
    }
}

impl TorrentStorage for Storage {
    fn init(&mut self, _: &ManagedTorrentShared, _: &TorrentMetadata) -> Result<()> {
        Ok(())
    }

    #[cfg(unix)]
    fn pread_exact(&self, id: usize, offset: u64, buf: &mut [u8]) -> Result<()> {
        Ok(std::os::unix::fs::FileExt::read_exact_at(&*self.open(id, false)?, buf, offset)?)
    }

    #[cfg(windows)]
    fn pread_exact(&self, id: usize, mut offset: u64, mut buf: &mut [u8]) -> Result<()> {
        let f = self.open(id, false)?;
        while !buf.is_empty() {
            let n = std::os::windows::fs::FileExt::seek_read(&*f, buf, offset)?;
            if n == 0 {
                bail!("fim do arquivo");
            }
            offset += n as u64;
            buf = &mut buf[n..];
        }
        Ok(())
    }

    fn pwrite_all(&self, id: usize, offset: u64, buf: &[u8]) -> Result<()> {
        if offset + buf.len() as u64 > *self.lens.get(id).context("arquivo inexistente")? {
            bail!("escrita fora do arquivo");
        }
        let f = self.open(id, true)?;
        #[cfg(unix)]
        std::os::unix::fs::FileExt::write_all_at(&*f, buf, offset)?;
        #[cfg(windows)]
        {
            let (mut offset, mut buf) = (offset, buf);
            while !buf.is_empty() {
                let n = std::os::windows::fs::FileExt::seek_write(&*f, buf, offset)?;
                if n == 0 {
                    bail!("não consegui gravar no disco");
                }
                offset += n as u64;
                buf = &buf[n..];
            }
        }
        Ok(())
    }

    // Verificar um torrent nunca cria, aumenta nem corta arquivos.
    fn ensure_file_length(&self, _: usize, _: u64) -> Result<()> {
        Ok(())
    }

    // Quem apaga arquivos é o Engine, que conhece os caminhos reais.
    fn remove_file(&self, _: usize, _: &Path) -> Result<()> {
        Ok(())
    }
    fn remove_directory_if_empty(&self, _: &Path) -> Result<()> {
        Ok(())
    }

    fn take(&self) -> Result<Box<dyn TorrentStorage>> {
        self.slots.lock().take();
        Ok(Box::new(Storage::new(self.layout.clone(), self.lens.to_vec())))
    }
}

/// Evita que o Windows preencha com zeros um arquivo grande antes de baixá-lo.
fn mark_sparse(_f: &File) {
    #[cfg(windows)]
    unsafe {
        use std::os::windows::io::AsRawHandle;
        let mut n = 0u32;
        windows_sys::Win32::System::IO::DeviceIoControl(
            _f.as_raw_handle() as _, windows_sys::Win32::System::Ioctl::FSCTL_SET_SPARSE,
            std::ptr::null(), 0, std::ptr::null_mut(), 0, &mut n, std::ptr::null_mut());
    }
}
