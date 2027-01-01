//! Leitura (somente leitura) dos dados do uTorrent / BitTorrent clássico.
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};

pub const INCOMPLETE_SUFFIX: &str = ".!ut";

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Int(i64),
    Bytes(Vec<u8>),
    List(Vec<Value>),
    Dict(BTreeMap<Vec<u8>, Value>),
}

impl Value {
    fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Dict(d) => d.get(key.as_bytes()),
            _ => None,
        }
    }
    fn bytes(&self) -> Option<&[u8]> {
        match self {
            Value::Bytes(b) => Some(b),
            _ => None,
        }
    }
    fn list(&self) -> &[Value] {
        match self {
            Value::List(l) => l,
            _ => &[],
        }
    }
    fn text(&self) -> String {
        self.bytes().map(text).unwrap_or_default()
    }
}

fn text(b: &[u8]) -> String {
    match std::str::from_utf8(b) {
        Ok(s) => s.to_owned(),
        Err(_) => b.iter().map(|&c| c as char).collect(), // latin-1
    }
}

pub fn bdecode(data: &[u8]) -> Result<Value> {
    decode(data, &mut 0, 0) // tolera lixo depois do valor
}

fn decode(d: &[u8], i: &mut usize, depth: usize) -> Result<Value> {
    if depth > 64 {
        bail!("arquivo aninhado demais");
    }
    let until = |i: &mut usize, end: u8| -> Result<String> {
        let len = d[*i..].iter().take(24).position(|&c| c == end).context("arquivo truncado")?;
        let s = std::str::from_utf8(&d[*i..*i + len])?.to_owned();
        *i += len + 1;
        Ok(s)
    };
    match d.get(*i).context("arquivo truncado")? {
        b'i' => {
            *i += 1;
            Ok(Value::Int(until(i, b'e')?.parse()?))
        }
        b'l' => {
            *i += 1;
            let mut out = vec![];
            while *d.get(*i).context("arquivo truncado")? != b'e' {
                out.push(decode(d, i, depth + 1)?);
            }
            *i += 1;
            Ok(Value::List(out))
        }
        b'd' => {
            *i += 1;
            let mut out = BTreeMap::new();
            while *d.get(*i).context("arquivo truncado")? != b'e' {
                let Value::Bytes(k) = decode(d, i, depth + 1)? else { bail!("chave inválida") };
                out.insert(k, decode(d, i, depth + 1)?);
            }
            *i += 1;
            Ok(Value::Dict(out))
        }
        b'0'..=b'9' => {
            let len: usize = until(i, b':')?.parse()?;
            let end = i.checked_add(len).context("tamanho inválido")?;
            let out = d.get(*i..end).context("arquivo truncado")?.to_vec();
            *i = end;
            Ok(Value::Bytes(out))
        }
        _ => bail!("byte inesperado na posição {i}"),
    }
}

#[derive(Debug, Clone, Default)]
pub struct Entry {
    pub key: String,
    /// None quando o .torrent não foi encontrado.
    pub torrent_file: Option<PathBuf>,
    /// Arquivo (torrent simples) ou pasta raiz (vários arquivos).
    pub path: PathBuf,
    pub caption: String,
    pub info_hash: Option<String>,
    pub started: bool,
    pub uploaded: u64,
    pub downloaded: u64,
    pub added_on: u64,
    pub completed_on: u64,
    pub label: String,
    pub trackers: Vec<String>,
    pub priorities: Vec<u8>,
    pub targets: BTreeMap<usize, String>,
    pub pieces_have: u32,
}

impl Entry {
    pub fn name(&self) -> String {
        if !self.caption.is_empty() {
            return self.caption.clone();
        }
        self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| self.key.clone())
    }
}

pub fn find_dir() -> Option<PathBuf> {
    ["APPDATA", "LOCALAPPDATA"]
        .iter()
        .filter_map(std::env::var_os)
        .flat_map(|b| ["uTorrent", "BitTorrent"].map(|n| PathBuf::from(&b).join(n)))
        .find(|d| d.join("resume.dat").is_file())
}

/// O uTorrent está aberto?
pub fn is_running() -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let out = std::process::Command::new("tasklist")
            .args(["/FO", "CSV", "/NH"])
            .creation_flags(0x0800_0000) // sem janela
            .output();
        if let Ok(out) = out {
            let s = String::from_utf8_lossy(&out.stdout).to_lowercase();
            return s.contains("\"utorrent.exe\"") || s.contains("\"bittorrent.exe\"");
        }
    }
    false
}

fn load(path: &Path) -> Result<Value> {
    let v = bdecode(&std::fs::read(path)?)?;
    if !matches!(v, Value::Dict(_)) {
        bail!("conteúdo inesperado");
    }
    Ok(v)
}

pub fn load_entries(dir: &Path) -> Result<Vec<Entry>> {
    let mut errors = vec![];
    let resume = ["resume.dat", "resume.dat.old"].iter().find_map(|name| {
        load(&dir.join(name)).map_err(|e| errors.push(format!("{name}: {e}"))).ok()
    });
    let Some(Value::Dict(resume)) = resume else {
        bail!("Não consegui ler o resume.dat ({}).", errors.join("; "));
    };
    // O uTorrent permite guardar os .torrent em outra pasta.
    let mut search = vec![dir.to_path_buf()];
    if let Ok(settings) = load(&dir.join("settings.dat")) {
        for key in ["dir_torrent_files", "dir_completed_torrents"] {
            if let Some(p) = settings.get(key).map(Value::text).filter(|s| !s.is_empty()) {
                search.push(dir.join(p));
            }
        }
    }
    let mut out = vec![];
    for (raw_key, d) in &resume {
        let Some(path) = d.get("path").map(Value::text).filter(|p| !p.is_empty()) else { continue };
        let key = text(raw_key);
        let base = key.rsplit(['\\', '/']).next().unwrap_or(&key).to_owned();
        let torrent_file = (!key.starts_with("magnet:") && !key.contains("://"))
            .then(|| search.iter().flat_map(|s| [s.join(&key), s.join(&base)]).find(|p| p.is_file()))
            .flatten();
        let num = |k: &str| match d.get(k) {
            Some(Value::Int(n)) => (*n).max(0) as u64,
            _ => 0,
        };
        let mut trackers = vec![];
        let raw = d.get("trackers");
        let items = match raw {
            Some(b @ Value::Bytes(_)) => std::slice::from_ref(b),
            Some(l) => l.list(),
            None => &[],
        };
        for item in items {
            for url in if item.bytes().is_some() { std::slice::from_ref(item) } else { item.list() } {
                let url = url.text().trim().to_owned();
                if url.contains("://") {
                    trackers.push(url);
                }
            }
        }
        out.push(Entry {
            torrent_file,
            path: dir.join(path), // caminhos absolutos substituem `dir`
            caption: d.get("caption").map(Value::text).unwrap_or_default(),
            info_hash: d.get("info").and_then(Value::bytes).filter(|b| b.len() == 20)
                .map(|b| b.iter().map(|x| format!("{x:02x}")).collect()),
            started: !matches!(d.get("started"), Some(Value::Int(0))),
            uploaded: num("uploaded"),
            downloaded: num("downloaded"),
            added_on: num("added_on"),
            completed_on: num("completed_on"),
            label: d.get("label").map(Value::text).filter(|s| !s.is_empty())
                .or_else(|| d.get("labels")?.list().first().map(Value::text)).unwrap_or_default(),
            trackers,
            priorities: d.get("prio").and_then(Value::bytes).unwrap_or_default().to_vec(),
            targets: d.get("targets").map(Value::list).unwrap_or_default().iter().filter_map(|t| {
                match t.list() {
                    [Value::Int(i), p @ Value::Bytes(_)] => Some((usize::try_from(*i).ok()?, p.text())),
                    _ => None,
                }
            }).collect(),
            pieces_have: d.get("have").and_then(Value::bytes).unwrap_or_default()
                .iter().map(|b| b.count_ones()).sum(),
            key,
        });
    }
    out.sort_by_key(|e| e.name().to_lowercase());
    Ok(out)
}

/// prio do uTorrent: 0x80 = não baixar; os demais valores são baixa/normal/alta.
pub fn wanted(prio: u8) -> bool {
    prio != 0 && prio < 0x80
}

/// Caminho completo de cada arquivo real (sem padding), como o uTorrent guardou.
pub fn layout(e: &Entry, files: &[PathBuf], multi: bool) -> Vec<PathBuf> {
    files.iter().enumerate().map(|(i, rel)| {
        let full = if !multi {
            e.path.clone()
        } else if let Some(t) = e.targets.get(&i) {
            e.path.join(t) // absoluto substitui
        } else {
            e.path.join(rel)
        };
        if !full.exists() {
            let partial = with_suffix(&full);
            if partial.exists() {
                return partial;
            }
        }
        full
    }).collect()
}

pub fn with_suffix(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(INCOMPLETE_SUFFIX);
    s.into()
}

pub fn without_suffix(p: &Path) -> Option<PathBuf> {
    p.to_str()?.strip_suffix(INCOMPLETE_SUFFIX).map(PathBuf::from)
}
