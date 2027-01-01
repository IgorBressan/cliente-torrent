//! Motor: guarda a lista de torrents e mantém o librqbit no estado desejado.
//!
//! A interface só altera os registros (`Rec`) e lê cópias (`Row`). Uma tarefa de fundo
//! compara o que o usuário quer com o que o librqbit está fazendo e corrige a diferença.
use std::{
    collections::{HashMap, HashSet},
    num::NonZeroU32,
    path::{Component, Path, PathBuf},
    sync::{Arc, atomic::{AtomicBool, Ordering}},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail};
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, DhtSessionConfig, ListenerOptions,
    ManagedTorrent, Session, SessionOptions, SessionPersistenceConfig, TorrentStatsState,
    storage::StorageFactoryExt,
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::{storage::{Factory, Layouts}, utorrent};

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Config {
    pub save_path: PathBuf,
    pub port: u16,
    pub download_kb: u32,
    pub upload_kb: u32,
    pub active_downloads: usize,
    pub active_seeds: usize,
    pub dht: bool,
    pub upnp: bool,
    /// Fechar a janela deixa o programa na bandeja.
    pub tray: bool,
    /// O aviso de que o programa continua na bandeja já apareceu.
    pub tray_told: bool,
    /// Oferecer os links magnet copiados em qualquer programa.
    pub clipboard: bool,
}

impl Default for Config {
    fn default() -> Self {
        let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
        Self {
            save_path: PathBuf::from(home.unwrap_or_default()).join("Downloads"),
            port: 26881,
            download_kb: 0,
            upload_kb: 0,
            active_downloads: 5,
            active_seeds: 10,
            dht: true,
            upnp: true,
            tray: true,
            tray_told: false,
            clipboard: false,
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct FileRec {
    pub path: PathBuf,
    pub len: u64,
    pub wanted: bool,
    pub pad: bool,
}

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Rec {
    pub hash: String,
    pub name: String,
    pub magnet: Option<String>, // Some enquanto faltam as informações do torrent
    pub save_dir: PathBuf,
    pub files: Vec<FileRec>,
    pub started: bool,
    pub had_data: bool,
    pub uploaded: u64,
    pub downloaded: u64,
    pub added: u64,
    pub completed: u64,
    pub label: String,
    pub trackers: Vec<String>,
    pub done: bool,

    #[serde(skip)]
    missing: bool,
    #[serde(skip)]
    moving: bool,
    #[serde(skip)]
    recheck: bool,
    #[serde(skip)]
    retry: bool,
    #[serde(skip)]
    selection_changed: bool,
    #[serde(skip)]
    error: Option<String>,
    #[serde(skip)]
    seen: (u64, u64), // contadores (baixado, enviado) já somados desta sessão
    #[serde(skip)]
    live: Snapshot,
}

#[derive(Clone, Default, Debug)]
pub struct Snapshot {
    pub phase: Phase,
    pub have: u64,
    pub total: u64,
    pub down: u64,
    pub up: u64,
    pub peers: usize,
    pub files: Vec<u64>,
}

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub enum Phase {
    #[default]
    Loading,
    Checking,
    Stopped,
    Queued,
    Live,
    Metadata,
    Missing,
    Moving,
    Error,
}

#[derive(Clone)]
pub struct Row {
    pub rec: Rec,
    pub live: Snapshot,
    pub error: Option<String>,
}

#[derive(PartialEq, Debug)]
pub enum Imported {
    Ok,
    Exists,
    NoData,
    Failed(String),
}

/// Conteúdo de um .torrent já interpretado.
#[derive(Clone)]
pub struct Parsed {
    pub hash: String,
    pub name: String,
    pub multi: bool,
    pub bytes: Vec<u8>,
    /// (caminho relativo, sem a pasta raiz; tamanho; é padding)
    pub files: Vec<(PathBuf, u64, bool)>,
}

struct Inner {
    recs: Vec<Rec>,
    config: Config,
    events: Vec<String>,
    dirty: bool,
    removals: Vec<(Rec, bool)>,
}

pub struct Engine {
    pub dir: PathBuf,
    inner: Arc<Mutex<Inner>>,
    session: Arc<Session>,
    layouts: Layouts,
    stop: Arc<AtomicBool>,
    worker: Option<tokio::task::JoinHandle<()>>,
    rt: tokio::runtime::Runtime,
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub fn atomic_write(path: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(data)?;
    f.sync_all()?;
    drop(f);
    Ok(std::fs::rename(&tmp, path)?)
}

/// Nome aceito pelo Windows, com as mesmas trocas que o uTorrent faz.
fn sanitize(name: &str) -> String {
    let mut s: String = name.chars()
        .map(|c| if c < ' ' || "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect();
    while s.ends_with(['.', ' ']) {
        s.pop();
    }
    let stem = s.split('.').next().unwrap_or("").to_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.ends_with(|c: char| c.is_ascii_digit()));
    if s.is_empty() || reserved { format!("_{s}") } else { s }
}

pub fn parse_torrent(bytes: &[u8]) -> Result<Parsed> {
    let t = librqbit::torrent_from_bytes(bytes)
        .context("arquivo .torrent inválido, ou de um formato novo (somente v2) ainda não aceito")?;
    let info = t.info.data.validate().context("arquivo .torrent inválido")?;
    let multi = info.info().files.is_some();
    let hash = t.info_hash.as_string();
    let name = info.name().map(|n| sanitize(&n)).unwrap_or_else(|| hash.clone());
    let files = info.iter_file_details().map(|f| {
        let mut rel = PathBuf::new();
        for c in f.filename.to_vec() {
            rel.push(sanitize(&c));
        }
        if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
            bail!("caminho inválido dentro do torrent");
        }
        Ok((rel, f.len, f.attrs().padding))
    }).collect::<Result<Vec<_>>>()?;
    Ok(Parsed { hash, name, multi, bytes: bytes.to_vec(), files })
}

pub fn parse_magnet(url: &str) -> Result<(String, String)> {
    let m = librqbit::Magnet::parse(url.trim()).ok().context("link magnet inválido")?;
    let hash = m.as_id20().context("este magnet é só v2, um formato ainda não aceito")?.as_string();
    let name = m.name.clone().unwrap_or_else(|| "Link magnet".into());
    Ok((hash, name))
}

pub fn default_dir() -> PathBuf {
    #[cfg(windows)]
    if let Some(d) = std::env::var_os("APPDATA") {
        return PathBuf::from(d).join("ClienteTorrent");
    }
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share/cliente-torrent")
}

fn bps(kb: u32) -> Option<NonZeroU32> {
    // O limitador do librqbit precisa caber ao menos um bloco de 16 KB.
    NonZeroU32::new(if kb == 0 { 0 } else { kb.max(16).saturating_mul(1024) })
}

fn any_file_exists(rec: &Rec) -> bool {
    rec.files.iter().any(|f| !f.pad && f.path.exists())
}

fn files_for(p: &Parsed, dir: &Path) -> Vec<FileRec> {
    let base = if p.multi { dir.join(&p.name) } else { dir.to_path_buf() };
    p.files.iter().map(|(rel, len, pad)| FileRec {
        path: if p.multi { base.join(rel) } else { base.join(&p.name) },
        len: *len, wanted: !*pad, pad: *pad,
    }).collect()
}

impl Engine {
    /// `local`: sem DHT, UPnP nem descoberta na rede (testes).
    pub fn new(dir: PathBuf, local: bool) -> Result<Self> {
        let torrents = dir.join("torrents");
        std::fs::create_dir_all(&torrents)
            .with_context(|| format!("não consegui criar a pasta {}", torrents.display()))?;
        let mut events = vec![];
        let config: Config = std::fs::read(dir.join("config.json")).ok()
            .and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let state = dir.join("lista.json");
        let mut recs: Vec<Rec> = match std::fs::read(&state) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| {
                // Nunca sobrescrever uma lista que não foi entendida.
                let keep = dir.join(format!("lista-danificada-{}.json", now()));
                let _ = std::fs::rename(&state, &keep);
                events.push(format!("A lista estava danificada ({e}). Guardei uma cópia em {}.", keep.display()));
                vec![]
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
            Err(e) => return Err(e).context("não consegui ler a lista de torrents"),
        };

        // Fechado entre tirar o .!ut e salvar a lista? Usa o nome que está no disco.
        for f in recs.iter_mut().flat_map(|r| &mut r.files) {
            if let Some(fin) = utorrent::without_suffix(&f.path).filter(|fin| !f.path.exists() && fin.exists()) {
                f.path = fin;
            }
        }

        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
        let layouts = Layouts::default();
        // A lista é nossa; do librqbit só interessam os mapas de progresso (.bitv).
        let progress = dir.join("progresso");
        let _ = std::fs::remove_file(progress.join("session.json"));
        let ipv4_only = local || std::net::UdpSocket::bind((std::net::Ipv6Addr::UNSPECIFIED, 0)).is_err();
        let options = |port: Option<u16>| SessionOptions {
            dht: (config.dht && !local).then(|| DhtSessionConfig {
                persistence: Some(librqbit::dht::DhtPersistenceConfig {
                    dump_interval: None,
                    config_filename: Some(dir.join("dht.json")),
                }),
                ..Default::default()
            }),
            fastresume: true,
            persistence: Some(SessionPersistenceConfig::Json { folder: Some(progress.clone()) }),
            listen: port.map(|p| ListenerOptions {
                listen_addr: if local { ([127, 0, 0, 1], p).into() }
                    else { (std::net::Ipv6Addr::UNSPECIFIED, p).into() },
                enable_upnp_port_forwarding: config.upnp && !local,
                ipv4_only,
                ..Default::default()
            }),
            default_storage_factory: Some(Factory(layouts.clone()).boxed()),
            concurrent_init_limit: Some(2),
            disable_local_service_discovery: local,
            ipv4_only,
            ratelimits: librqbit::limits::LimitsConfig {
                upload_bps: bps(config.upload_kb),
                download_bps: bps(config.download_kb),
            },
            ..Default::default()
        };
        let first = if local { 0 } else { config.port };
        let session = rt.block_on(async {
            match Session::new_with_opts(config.save_path.clone(), options(Some(first))).await {
                Ok(s) => Ok(s),
                Err(e) => {
                    events.push(format!("A porta {first} não está disponível; usei outra. ({e:#})"));
                    match Session::new_with_opts(config.save_path.clone(), options(Some(0))).await {
                        Ok(s) => Ok(s),
                        Err(_) => Session::new_with_opts(config.save_path.clone(), options(None)).await,
                    }
                }
            }
        }).context("não consegui iniciar a rede")?;

        let inner = Arc::new(Mutex::new(Inner { recs, config, events, dirty: false, removals: vec![] }));
        let stop = Arc::new(AtomicBool::new(false));
        let worker = Worker {
            dir: dir.clone(), inner: inner.clone(), session: session.clone(), layouts: layouts.clone(),
            handles: HashMap::new(), next_id: 0, resolving: HashMap::new(), saved: Instant::now(),
        };
        let worker = Some(rt.spawn(worker.run(stop.clone())));
        Ok(Self { dir, inner, session, layouts, stop, worker, rt })
    }

    #[cfg(test)]
    pub fn listen_addr(&self) -> Option<std::net::SocketAddr> {
        self.session.listen_addr()
    }

    pub fn rows(&self) -> Vec<Row> {
        self.inner.lock().recs.iter()
            .map(|r| Row { live: r.live.clone(), error: r.error.clone(), rec: r.clone() }).collect()
    }

    pub fn take_events(&self) -> Vec<String> {
        std::mem::take(&mut self.inner.lock().events)
    }

    pub fn config(&self) -> Config {
        self.inner.lock().config.clone()
    }

    pub fn set_config(&self, c: Config) -> Result<()> {
        self.session.ratelimits.set_download_bps(bps(c.download_kb));
        self.session.ratelimits.set_upload_bps(bps(c.upload_kb));
        atomic_write(&self.dir.join("config.json"), &serde_json::to_vec_pretty(&c)?)?;
        self.inner.lock().config = c;
        Ok(())
    }

    fn torrent_path(dir: &Path, hash: &str) -> PathBuf {
        dir.join("torrents").join(format!("{hash}.torrent"))
    }

    pub fn contains(&self, hash: &str) -> bool {
        self.inner.lock().recs.iter().any(|r| r.hash == hash)
    }

    fn insert(&self, rec: Rec, torrent: Option<&[u8]>) -> Result<()> {
        if let Some(b) = torrent {
            atomic_write(&Self::torrent_path(&self.dir, &rec.hash), b)?;
        }
        let mut g = self.inner.lock();
        if g.recs.iter().any(|r| r.hash == rec.hash) {
            bail!("Este torrent já está na lista.");
        }
        g.removals.retain(|(r, delete)| r.hash != rec.hash || *delete);
        g.recs.push(rec);
        save(&self.dir, &mut g)
    }

    pub fn add_torrent(&self, p: &Parsed, dir: &Path, wanted: &[bool], started: bool) -> Result<()> {
        if self.contains(&p.hash) {
            bail!("Este torrent já está na lista.");
        }
        let mut files = files_for(p, dir);
        for (f, w) in files.iter_mut().zip(wanted) {
            f.wanted = *w && !f.pad;
        }
        self.insert(Rec {
            hash: p.hash.clone(), name: p.name.clone(), save_dir: dir.into(), files, started,
            added: now(), ..Default::default()
        }, Some(&p.bytes))
    }

    pub fn add_magnet(&self, url: &str, dir: &Path, started: bool) -> Result<()> {
        let (hash, name) = parse_magnet(url)?;
        self.insert(Rec {
            hash, name, magnet: Some(url.trim().into()), save_dir: dir.into(), started,
            added: now(), ..Default::default()
        }, None)
    }

    pub fn import(&self, e: &utorrent::Entry, all_paused: bool) -> Imported {
        self.try_import(e, all_paused).unwrap_or_else(|err| Imported::Failed(format!("{err:#}")))
    }

    fn try_import(&self, e: &utorrent::Entry, all_paused: bool) -> Result<Imported> {
        let started = e.started && !all_paused;
        let base = Rec {
            name: e.name(), started, uploaded: e.uploaded, downloaded: e.downloaded,
            added: if e.added_on > 0 { e.added_on } else { now() },
            completed: e.completed_on, label: e.label.clone(), trackers: e.trackers.clone(),
            save_dir: e.path.parent().unwrap_or(&e.path).into(), ..Default::default()
        };
        let Some(file) = &e.torrent_file else {
            // Magnet que ainda não tinha as informações.
            let (Some(hash), 0) = (&e.info_hash, e.pieces_have) else {
                bail!("o arquivo .torrent não foi encontrado na pasta do uTorrent");
            };
            if self.contains(hash) {
                return Ok(Imported::Exists);
            }
            self.insert(Rec { magnet: Some(format!("magnet:?xt=urn:btih:{hash}")), hash: hash.clone(), ..base }, None)?;
            return Ok(Imported::Ok);
        };
        let p = parse_torrent(&std::fs::read(file)?)?;
        if self.contains(&p.hash) {
            return Ok(Imported::Exists);
        }
        // O uTorrent não conta os arquivos de padding.
        let real: Vec<usize> = (0..p.files.len()).filter(|&i| !p.files[i].2).collect();
        let rels: Vec<PathBuf> = real.iter().map(|&i| p.files[i].0.clone()).collect();
        let mut files = files_for(&p, &base.save_dir);
        for (&i, path) in real.iter().zip(utorrent::layout(e, &rels, p.multi)) {
            files[i].path = path;
        }
        if e.priorities.len() == real.len() {
            for (&i, &v) in real.iter().zip(&e.priorities) {
                files[i].wanted = utorrent::wanted(v);
            }
        } else if e.priorities.len() == files.len() {
            for (f, &v) in files.iter_mut().zip(&e.priorities) {
                f.wanted = !f.pad && utorrent::wanted(v);
            }
        }
        let rec = Rec { hash: p.hash.clone(), files, had_data: e.pieces_have > 0, ..base };
        let missing = rec.had_data && !any_file_exists(&rec);
        self.insert(rec, Some(&p.bytes))?;
        Ok(if missing { Imported::NoData } else { Imported::Ok })
    }

    fn edit(&self, hash: &str, f: impl FnOnce(&mut Rec)) {
        let mut g = self.inner.lock();
        if let Some(r) = g.recs.iter_mut().find(|r| r.hash == hash) {
            f(r);
            g.dirty = true;
        }
    }

    pub fn start(&self, hash: &str) {
        self.edit(hash, |r| {
            r.started = true;
            r.retry = r.error.take().is_some();
        });
    }

    /// Os dados sumiram e o usuário aceitou baixar do zero.
    pub fn start_over(&self, hash: &str) {
        self.edit(hash, |r| {
            r.started = true;
            r.had_data = false;
            r.missing = false;
            r.recheck = true;
        });
    }

    pub fn stop(&self, hash: &str) {
        self.edit(hash, |r| r.started = false);
    }

    pub fn recheck(&self, hash: &str) {
        self.edit(hash, |r| {
            r.error = None;
            r.recheck = true;
        });
    }

    pub fn select_file(&self, hash: &str, index: usize, wanted: bool) {
        self.edit(hash, |r| {
            if let Some(f) = r.files.get_mut(index) {
                f.wanted = wanted;
                r.selection_changed = true;
            }
        });
    }

    pub fn remove(&self, hash: &str, delete_files: bool) {
        let mut g = self.inner.lock();
        if let Some(i) = g.recs.iter().position(|r| r.hash == hash) {
            let rec = g.recs.remove(i);
            g.removals.push((rec, delete_files));
            g.dirty = true;
        }
    }

    /// Os arquivos já estão em outra pasta: aponta para lá e verifica.
    pub fn relocate(&self, hash: &str, dir: &Path) {
        self.edit(hash, |r| {
            for f in &mut r.files {
                if let Ok(rel) = f.path.strip_prefix(&r.save_dir) {
                    f.path = dir.join(rel);
                }
            }
            r.save_dir = dir.into();
            r.missing = false;
            r.error = None;
            r.recheck = true;
        });
    }

    /// Move os arquivos para outra pasta, sem sobrescrever nada.
    pub fn move_to(&self, hash: &str, dir: &Path) {
        let mut job = None;
        self.edit(hash, |r| {
            if !r.moving && r.save_dir != dir {
                r.moving = true;
                job = Some((r.save_dir.clone(), r.files.clone()));
            }
        });
        let Some((from, files)) = job else { return };
        let (inner, layouts, session) = (self.inner.clone(), self.layouts.clone(), self.session.clone());
        let (hash, dir) = (hash.to_owned(), dir.to_path_buf());
        self.rt.spawn(async move {
            // Espera o torrent parar e soltar os arquivos.
            while let Some(h) = find(&session, &hash) {
                if h.live().is_none() && !matches!(h.stats().state, TorrentStatsState::Initializing { .. }) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            layouts.set(&hash, files.iter().map(|f| f.path.clone()).collect());
            let (d, f2) = (dir.clone(), files.clone());
            let result = tokio::task::spawn_blocking(move || move_files(&f2, &from, &d)).await
                .unwrap_or_else(|e| Err(e.into()));
            let mut g = inner.lock();
            let mut event = None;
            if let Some(r) = g.recs.iter_mut().find(|r| r.hash == hash) {
                r.moving = false;
                match result {
                    Ok(paths) => {
                        layouts.set(&hash, paths.clone());
                        r.files.iter_mut().zip(paths).for_each(|(f, p)| f.path = p);
                        event = Some(format!("Movido para {}: {}", dir.display(), r.name));
                        r.save_dir = dir;
                    }
                    Err(e) => event = Some(format!("Não consegui mover {}: {e:#}", r.name)),
                }
            }
            g.events.extend(event);
            g.dirty = true;
        });
    }

    /// Salva tudo e encerra.
    pub fn close(mut self) -> Result<()> {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(w) = self.worker.take() {
            let _ = self.rt.block_on(async { tokio::time::timeout(Duration::from_secs(10), w).await });
        }
        self.rt.block_on(self.session.stop());
        let result = save(&self.dir, &mut self.inner.lock());
        self.rt.shutdown_timeout(Duration::from_millis(300));
        result
    }
}

fn save(dir: &Path, g: &mut Inner) -> Result<()> {
    atomic_write(&dir.join("lista.json"), &serde_json::to_vec(&g.recs)?)
        .context("não consegui salvar a lista")?;
    g.dirty = false;
    Ok(())
}

fn find(session: &Arc<Session>, hash: &str) -> Option<Arc<ManagedTorrent>> {
    session.with_torrents(|it| it.map(|(_, t)| t.clone()).find(|t| t.info_hash().as_string() == hash))
}

/// Copia ou renomeia todos os arquivos; os originais só saem depois que tudo deu certo.
fn move_files(files: &[FileRec], from: &Path, to: &Path) -> Result<Vec<PathBuf>> {
    let plan: Vec<PathBuf> = files.iter()
        .map(|f| f.path.strip_prefix(from).map(|r| to.join(r)).unwrap_or_else(|_| f.path.clone())).collect();
    let jobs: Vec<_> = files.iter().zip(&plan)
        .filter(|(f, new)| !f.pad && f.path != **new && f.path.exists()).collect();
    for (_, new) in &jobs {
        if new.exists() {
            bail!("já existe um arquivo em {}", new.display());
        }
    }
    let mut renamed: Vec<(&Path, &Path)> = vec![];
    let mut copied: Vec<(&Path, &Path)> = vec![];
    let result = (|| -> Result<()> {
        for (f, new) in &jobs {
            std::fs::create_dir_all(new.parent().context("caminho inválido")?)?;
            if std::fs::rename(&f.path, new).is_ok() {
                renamed.push((&f.path, new));
            } else {
                copied.push((&f.path, new));
                let n = std::fs::copy(&f.path, new)?;
                if n != std::fs::metadata(&f.path)?.len() {
                    bail!("a cópia de {} ficou incompleta", f.path.display());
                }
            }
        }
        Ok(())
    })();
    if let Err(e) = result {
        for (old, new) in renamed {
            let _ = std::fs::rename(new, old);
        }
        for (_, new) in copied {
            let _ = std::fs::remove_file(new);
        }
        return Err(e);
    }
    for (old, _) in &copied {
        let _ = std::fs::remove_file(old);
    }
    remove_empty_dirs(jobs.iter().map(|(f, _)| f.path.as_path()), from);
    Ok(plan)
}

/// Remove pastas que ficaram vazias, sem nunca apagar `root` nem algo fora dela.
fn remove_empty_dirs<'a>(files: impl Iterator<Item = &'a Path>, root: &Path) {
    let mut dirs: Vec<&Path> = files.flat_map(|f| f.ancestors().skip(1))
        .filter(|d| d.starts_with(root) && *d != root).collect();
    dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
    dirs.dedup();
    for d in dirs {
        let _ = std::fs::remove_dir(d); // só funciona em pasta vazia
    }
}

struct Worker {
    dir: PathBuf,
    inner: Arc<Mutex<Inner>>,
    session: Arc<Session>,
    layouts: Layouts,
    handles: HashMap<String, Arc<ManagedTorrent>>,
    next_id: usize,
    resolving: HashMap<String, tokio::task::JoinHandle<Result<Vec<u8>>>>,
    saved: Instant,
}

impl Worker {
    async fn run(mut self, stop: Arc<AtomicBool>) {
        while !stop.load(Ordering::SeqCst) {
            self.tick().await;
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
        self.tick().await; // aplica remoções pendentes e soma os contadores finais
        self.resolving.values().for_each(|t| t.abort());
    }

    fn edit<R>(&self, hash: &str, f: impl FnOnce(&mut Rec) -> R) -> Option<R> {
        self.inner.lock().recs.iter_mut().find(|r| r.hash == hash).map(f)
    }

    fn event(&self, text: String) {
        self.inner.lock().events.push(text);
    }

    async fn forget(&mut self, hash: &str) {
        if let Some(h) = self.handles.remove(hash) {
            let _ = self.session.delete(h.info_hash().into(), false).await;
        }
        // Sem isto a próxima abertura confiaria no progresso antigo.
        let _ = std::fs::remove_file(self.dir.join("progresso").join(format!("{hash}.bitv")));
    }

    async fn tick(&mut self) {
        self.removals().await;
        let (recs, config) = {
            let g = self.inner.lock();
            (g.recs.clone(), g.config.clone())
        };
        self.metadata(&recs).await;
        let (mut downloads, mut seeds) = (0, 0);
        for rec in recs {
            if rec.magnet.is_none() {
                self.torrent(rec, &config, &mut downloads, &mut seeds).await;
            }
        }
        let mut g = self.inner.lock();
        let wait = if g.dirty { 1 } else { 60 };
        if self.saved.elapsed() > Duration::from_secs(wait) {
            if let Err(e) = save(&self.dir, &mut g) {
                g.events.push(format!("{e:#}"));
            }
            self.saved = Instant::now();
        }
    }

    async fn removals(&mut self) {
        let removals = std::mem::take(&mut self.inner.lock().removals);
        for (rec, delete) in removals {
            if let Some(t) = self.resolving.remove(&rec.hash) {
                t.abort();
            }
            self.forget(&rec.hash).await;
            self.layouts.remove(&rec.hash);
            if !self.inner.lock().recs.iter().any(|r| r.hash == rec.hash) {
                let _ = std::fs::remove_file(Engine::torrent_path(&self.dir, &rec.hash));
            }
            if delete {
                let paths: Vec<&Path> = rec.files.iter().filter(|f| !f.pad).map(|f| f.path.as_path()).collect();
                for p in &paths {
                    if let Err(e) = std::fs::remove_file(p)
                        && e.kind() != std::io::ErrorKind::NotFound
                    {
                        self.event(format!("Não consegui apagar {}: {e}", p.display()));
                    }
                }
                remove_empty_dirs(paths.into_iter(), &rec.save_dir);
            }
        }
    }

    /// Magnets: busca as informações do torrent com as outras pessoas da rede.
    async fn metadata(&mut self, recs: &[Rec]) {
        for rec in recs.iter().filter(|r| r.magnet.is_some()) {
            let running = self.resolving.contains_key(&rec.hash);
            if !rec.started {
                if let Some(t) = self.resolving.remove(&rec.hash) {
                    t.abort();
                }
            } else if !running && rec.error.is_none() {
                let (session, url, trackers) = (self.session.clone(), rec.magnet.clone().unwrap(), rec.trackers.clone());
                self.resolving.insert(rec.hash.clone(), tokio::spawn(async move {
                    let mut url = url;
                    for t in trackers {
                        url.push_str("&tr=");
                        url.push_str(&encode(&t));
                    }
                    let opts = AddTorrentOptions { list_only: true, ..Default::default() };
                    match session.add_torrent(AddTorrent::from_url(url), Some(opts)).await? {
                        AddTorrentResponse::ListOnly(l) => Ok(l.torrent_bytes.to_vec()),
                        _ => bail!("resposta inesperada"),
                    }
                }));
            }
            let phase = if rec.started { Phase::Metadata } else { Phase::Stopped };
            self.edit(&rec.hash, |r| r.live = Snapshot {
                phase: if r.error.is_some() { Phase::Error } else { phase }, ..Default::default()
            });
        }
        let ready: Vec<String> = self.resolving.iter().filter(|(_, t)| t.is_finished()).map(|(h, _)| h.clone()).collect();
        for hash in ready {
            let result = match self.resolving.remove(&hash).unwrap().await {
                Ok(r) => r,
                Err(_) => continue, // cancelado
            };
            let done = result.and_then(|bytes| {
                let p = parse_torrent(&bytes)?;
                atomic_write(&Engine::torrent_path(&self.dir, &hash), &bytes)?;
                Ok(p)
            });
            self.edit(&hash, |r| match done {
                Ok(p) => {
                    r.files = files_for(&p, &r.save_dir);
                    r.name = p.name;
                    // Os trackers do link não vêm nas informações recebidas.
                    if let Ok(m) = librqbit::Magnet::parse(r.magnet.as_deref().unwrap_or("")) {
                        r.trackers.extend(m.trackers);
                    }
                    r.magnet = None;
                }
                Err(e) => r.error = Some(format!("{e:#}")),
            });
            self.inner.lock().dirty = true;
        }
    }

    async fn torrent(&mut self, rec: Rec, config: &Config, downloads: &mut usize, seeds: &mut usize) {
        let hash = rec.hash.clone();
        if rec.recheck {
            self.forget(&hash).await;
            self.edit(&hash, |r| r.recheck = false);
        }
        if !self.handles.contains_key(&hash) {
            if rec.moving {
                return;
            }
            // Disco externo desligado: nunca recomeçar do zero sozinho. Volta quando os
            // arquivos reaparecerem.
            let missing = rec.had_data && !any_file_exists(&rec);
            if missing || (rec.error.is_some() && !rec.retry) {
                self.edit(&hash, |r| {
                    r.missing = missing;
                    r.live = Snapshot {
                        phase: if missing { Phase::Missing } else { Phase::Error },
                        total: r.files.iter().filter(|f| f.wanted).map(|f| f.len).sum(),
                        ..Default::default()
                    };
                });
                return;
            }
            let result = self.open(&rec).await;
            self.edit(&hash, |r| {
                r.missing = false;
                r.retry = false;
                r.selection_changed = false;
                r.seen = (0, 0);
                r.error = result.as_ref().err().map(|e| format!("{e:#}"));
            });
            match result {
                Ok(h) => { self.handles.insert(hash.clone(), h); }
                Err(_) => return,
            }
        }
        let h = self.handles[&hash].clone();
        let mut st = h.stats();

        if matches!(st.state, TorrentStatsState::Error) {
            let missing = rec.had_data && !any_file_exists(&rec);
            if missing || rec.retry {
                // Recomeça do zero o objeto do librqbit, com verificação completa.
                self.forget(&hash).await;
                self.edit(&hash, |r| { r.error = None; r.retry = false; });
                return;
            }
            self.edit(&hash, |r| {
                r.error = Some(friendly(st.error.as_deref().unwrap_or("erro desconhecido")));
                r.live.phase = Phase::Error;
                (r.live.down, r.live.up, r.live.peers) = (0, 0, 0);
            });
            return;
        }

        let checking = matches!(st.state, TorrentStatsState::Initializing { .. });
        if rec.selection_changed && !checking {
            // O librqbit pede parar antes de mudar a seleção de um torrent concluído.
            if h.live().is_some() {
                let _ = self.session.pause(&h).await;
            }
            let wanted: HashSet<usize> = wanted(&rec).into_iter().collect();
            match self.session.update_only_files(&h, &wanted).await {
                Ok(()) => { self.edit(&hash, |r| r.selection_changed = false); }
                Err(e) => self.event(format!("Não consegui mudar a seleção: {e:#}")),
            }
            st = h.stats();
        }

        // Fila: só os primeiros N ficam ativos.
        let mut queued = false;
        if !checking {
            let run = rec.started && !rec.moving && {
                let (used, limit) = if st.finished { (seeds, config.active_seeds) }
                    else { (downloads, config.active_downloads) };
                queued = *used >= limit;
                if !queued {
                    *used += 1;
                }
                !queued
            };
            let result = match (&st.state, run) {
                (TorrentStatsState::Paused, true) => {
                    // O disco pode ter sumido enquanto o torrent esteve parado.
                    if rec.had_data && !any_file_exists(&rec) {
                        self.forget(&hash).await;
                        return;
                    }
                    self.session.unpause(&h).await
                }
                (TorrentStatsState::Live, false) => {
                    self.count(&hash, &st);
                    self.session.pause(&h).await
                }
                _ => Ok(()),
            };
            if let Err(e) = result {
                self.event(format!("{}: {e:#}", rec.name));
            }
        }
        self.count(&hash, &st);
        if !checking {
            self.finish_names(&rec, &st.file_progress);
        }

        let live = st.live.as_ref();
        let snap = Snapshot {
            phase: match st.state {
                TorrentStatsState::Initializing { .. } => Phase::Checking,
                _ if rec.moving => Phase::Moving,
                _ if !rec.started => Phase::Stopped,
                _ if queued => Phase::Queued,
                _ => Phase::Live,
            },
            have: st.progress_bytes,
            total: st.total_bytes,
            down: live.map_or(0, |l| l.download_speed.as_bytes()),
            up: live.map_or(0, |l| l.upload_speed.as_bytes()),
            peers: live.map_or(0, |l| l.snapshot.peer_stats.live as usize),
            files: st.file_progress.clone(),
        };
        let finished = !checking && st.finished && st.total_bytes > 0;
        let event = self.edit(&hash, |r| {
            r.live = snap;
            r.had_data |= !checking && st.progress_bytes > 0;
            let news = finished && !r.done && r.seen.0 > 0;
            if finished && !r.done && r.completed == 0 {
                r.completed = now();
            }
            if !checking {
                r.done = finished;
            }
            news.then(|| format!("Concluído: {}", r.name))
        }).flatten();
        if finished {
            for f in rec.files.iter().filter(|f| f.wanted && f.len == 0 && !f.path.exists()) {
                let _ = f.path.parent().map(std::fs::create_dir_all);
                let _ = std::fs::OpenOptions::new().create_new(true).write(true).open(&f.path);
            }
        }
        if let Some(e) = event {
            let mut g = self.inner.lock();
            g.events.push(e);
            g.dirty = true;
        }
    }

    async fn open(&mut self, rec: &Rec) -> Result<Arc<ManagedTorrent>> {
        let bytes = std::fs::read(Engine::torrent_path(&self.dir, &rec.hash))
            .context("não consegui ler a cópia do arquivo .torrent")?;
        self.layouts.set(&rec.hash, rec.files.iter().map(|f| f.path.clone()).collect());
        let id = self.next_id;
        self.next_id += 1;
        let opts = AddTorrentOptions {
            paused: true, // verifica e espera a fila decidir
            overwrite: true,
            only_files: Some(wanted(rec)),
            output_folder: Some(rec.save_dir.to_string_lossy().into_owned()),
            preferred_id: Some(id),
            trackers: Some(rec.trackers.clone()),
            ..Default::default()
        };
        self.session.add_torrent(AddTorrent::from_bytes(bytes), Some(opts)).await?
            .into_handle().context("resposta inesperada")
    }

    /// Soma o que foi baixado/enviado; os contadores do librqbit zeram a cada pausa.
    fn count(&self, hash: &str, st: &librqbit::TorrentStats) {
        let current = st.live.as_ref().map_or((0, 0), |l| (l.snapshot.fetched_bytes, l.snapshot.uploaded_bytes));
        self.edit(hash, |r| {
            let add = |cur: u64, seen: u64| if cur >= seen { cur - seen } else { cur };
            r.downloaded += add(current.0, r.seen.0);
            r.uploaded += add(current.1, r.seen.1);
            r.seen = current;
        });
    }

    /// Tira o sufixo .!ut que o uTorrent põe nos arquivos incompletos.
    fn finish_names(&self, rec: &Rec, progress: &[u64]) {
        for (i, f) in rec.files.iter().enumerate() {
            let Some(fin) = utorrent::without_suffix(&f.path) else { continue };
            if rec.moving || progress.get(i).is_none_or(|&p| p < f.len) || fin.exists() {
                continue;
            }
            match std::fs::rename(&f.path, &fin) {
                Ok(()) => {
                    let mut g = self.inner.lock();
                    if let Some(r) = g.recs.iter_mut().find(|r| r.hash == rec.hash && r.files[i].path == f.path) {
                        r.files[i].path = fin;
                        self.layouts.set(&rec.hash, r.files.iter().map(|f| f.path.clone()).collect());
                    }
                    let _ = save(&self.dir, &mut g); // o nome novo não pode se perder
                }
                Err(_) => {} // antivírus ou outro programa usando; tenta de novo depois
            }
        }
    }
}

fn wanted(rec: &Rec) -> Vec<usize> {
    rec.files.iter().enumerate().filter(|(_, f)| f.wanted).map(|(i, _)| i).collect()
}

fn friendly(e: &str) -> String {
    let lower = e.to_lowercase();
    if lower.contains("os error 112") || lower.contains("no space") || lower.contains("os error 39)") {
        return "O disco está cheio".into();
    }
    if lower.contains("os error 5)") || lower.contains("permission denied") {
        return "Sem permissão para gravar na pasta".into();
    }
    if lower.contains("os error 32)") {
        return "Outro programa está usando o arquivo".into();
    }
    e.lines().next().unwrap_or(e).to_owned()
}

fn encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() }
        else { format!("%{b:02X}") }).collect()
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
