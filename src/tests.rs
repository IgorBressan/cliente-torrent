use super::*;
use std::{net::SocketAddr, io::{Read, Write}, net::TcpListener};
use tempfile::TempDir;

const PIECE: usize = 16384;

fn random(n: usize) -> Vec<u8> {
    use std::hash::{BuildHasher, Hasher};
    let mut x = std::collections::hash_map::RandomState::new().build_hasher().finish() | 1;
    (0..n).map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; (x >> 24) as u8 }).collect()
}

fn put(p: &Path, data: &[u8]) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, data).unwrap();
}

/// Tracker HTTP mínimo que sempre responde com o mesmo endereço.
fn tracker(peer: Arc<Mutex<Option<SocketAddr>>>) -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/announce", l.local_addr().unwrap());
    std::thread::spawn(move || for s in l.incoming() {
        let mut s = s.unwrap();
        let _ = s.read(&mut [0u8; 4096]);
        let mut body = b"d8:intervali1e5:peers".to_vec();
        match *peer.lock() {
            Some(SocketAddr::V4(a)) => {
                body.extend(b"6:");
                body.extend(a.ip().octets());
                body.extend(a.port().to_be_bytes());
            }
            _ => body.extend(b"0:"),
        }
        body.push(b'e');
        let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
        let _ = s.write_all(&body);
    });
    url
}

fn torrent(path: &Path, tracker: &str) -> Vec<u8> {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _in = rt.enter();
    let t = rt.block_on(librqbit::create_torrent(path, librqbit::CreateTorrentOptions {
        piece_length: Some(PIECE as u32), trackers: vec![tracker.into()], ..Default::default()
    }, &librqbit::spawn_utils::BlockingSpawner::new(1))).unwrap();
    t.as_bytes().unwrap().to_vec()
}

fn b(s: impl AsRef<[u8]>) -> Vec<u8> {
    let s = s.as_ref();
    [format!("{}:", s.len()).as_bytes(), s].concat()
}

struct World { tmp: TempDir, ut: PathBuf, peer: Arc<Mutex<Option<SocketAddr>>>, tracker: String }

impl World {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let ut = tmp.path().join("uTorrent");
        std::fs::create_dir(&ut).unwrap();
        let peer = Arc::new(Mutex::new(None));
        Self { tracker: tracker(peer.clone()), tmp, ut, peer }
    }
    fn p(&self, s: &str) -> PathBuf {
        self.tmp.path().join(s)
    }
    fn engine(&self, name: &str) -> Engine {
        Engine::new(self.p(name), true).unwrap()
    }
    /// Grava o .torrent e um resume.dat com um torrent só.
    fn resume(&self, torrent: &[u8], path: &Path, started: bool, have: &[u8], extra: &[(&str, Vec<u8>)]) {
        std::fs::write(self.ut.join("t.torrent"), torrent).unwrap();
        let mut d = b"d".to_vec();
        let started = format!("i{}e", if started { 2 } else { 0 }).into_bytes();
        let mut keys = vec![("path", b(path.to_str().unwrap())), ("started", started), ("have", b(have))];
        keys.extend(extra.iter().cloned());
        keys.sort();
        for (k, v) in keys {
            d.extend(b(k));
            d.extend(v);
        }
        d.push(b'e');
        std::fs::write(self.ut.join("resume.dat"),
            [b"d".to_vec(), b(".fileguard"), b("X"), b("t.torrent"), d, b"e".to_vec()].concat()).unwrap();
    }
    fn import(&self, e: &Engine) -> Imported {
        e.import(&utorrent::load_entries(&self.ut).unwrap()[0], false)
    }
    fn seed(&self, bytes: &[u8]) -> Engine {
        let e = self.engine("seed_state");
        e.add_torrent(&parse_torrent(bytes).unwrap(), &self.p("seed"), &[], true).unwrap();
        wait(&e, |r| r.live.phase == Phase::Live && r.rec.done);
        *self.peer.lock() = e.listen_addr();
        e
    }
}

fn wait(e: &Engine, f: impl Fn(&Row) -> bool) -> Row {
    let start = Instant::now();
    loop {
        let row = e.rows().remove(0);
        if f(&row) {
            return row;
        }
        assert!(start.elapsed().as_secs() < 25, "tempo esgotado: {:?} {:?} {:?}", row.live, row.error, e.take_events());
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>, SystemTime)> {
    let mut v: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path())
        .map(|p| (p.clone(), std::fs::read(&p).unwrap(), p.metadata().unwrap().modified().unwrap())).collect();
    v.sort();
    v
}

#[test]
fn continues_partial_file_and_restores_name() {
    let w = World::new();
    let data = random(PIECE * 40 + 777);
    put(&w.p("seed/filme.mkv"), &data);
    let t = torrent(&w.p("seed/filme.mkv"), &w.tracker);
    let mut partial = vec![0; data.len()];
    partial[..PIECE * 25].copy_from_slice(&data[..PIECE * 25]);
    put(&w.p("dl/Olá.mkv.!ut"), &partial);
    w.resume(&t, &w.p("dl/Olá.mkv"), true, &[0xff, 0xff, 0xff, 1], &[
        ("uploaded", b"i1234e".to_vec()), ("downloaded", b"i5678e".to_vec()), ("caption", b("Meu filme")),
        ("added_on", b"i1700000000e".to_vec()), ("prio", b([8]))]);
    let before = snapshot(&w.ut);
    let e = w.engine("state");
    assert_eq!(w.import(&e), Imported::Ok);
    assert_eq!(w.import(&e), Imported::Exists);
    let row = wait(&e, |r| r.live.phase == Phase::Live);
    assert_eq!(row.live.have, PIECE as u64 * 25);
    assert_eq!((row.rec.name.as_str(), row.rec.uploaded, row.rec.added), ("Meu filme", 1234, 1700000000));

    let seed = w.seed(&t);
    wait(&e, |r| r.rec.done);
    let end = Instant::now();
    while !w.p("dl/Olá.mkv").exists() {
        assert!(end.elapsed().as_secs() < 10);
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!w.p("dl/Olá.mkv.!ut").exists());
    let row = wait(&e, |r| r.rec.downloaded > 5678);
    assert!(row.rec.downloaded - 5678 <= PIECE as u64 * 17, "baixou de novo o que já tinha");
    e.close().unwrap();
    assert_eq!(std::fs::read(w.p("dl/Olá.mkv")).unwrap(), data);
    assert!(snapshot(&w.ut) == before, "a pasta do uTorrent mudou");

    let e = w.engine("state");
    let row = wait(&e, |r| r.live.phase == Phase::Live);
    assert_eq!(row.live.have, data.len() as u64);
    assert_eq!(row.rec.name, "Meu filme");
    e.close().unwrap();
    seed.close().unwrap();
}

#[test]
fn multi_file_paths_selection_and_stopped() {
    let w = World::new();
    let files = [("a.bin", random(PIECE * 3)), ("sub/b.bin", random(PIECE * 2)), ("c.bin", random(PIECE * 2))];
    for (n, d) in &files {
        put(&w.p("orig/Pacote").join(n), d);
    }
    let t = torrent(&w.p("orig/Pacote"), &w.tracker);
    let p = parse_torrent(&t).unwrap();
    let at = |n: &str| p.files.iter().position(|f| f.0 == Path::new(n)).unwrap();
    put(&w.p("dl/Outro Nome/a.bin"), &files[0].1);
    put(&w.p("longe.bin"), &files[2].1);
    let mut prio = [8u8; 3];
    prio[at("sub/b.bin")] = 0x80;
    let targets = [b"ll".to_vec(), format!("i{}e", at("c.bin")).into_bytes(),
        b(w.p("longe.bin").to_str().unwrap()), b"ee".to_vec()].concat();
    w.resume(&t, &w.p("dl/Outro Nome"), false, &[0x1f], &[("prio", b(prio)), ("targets", targets), ("label", b("Jogos"))]);
    let e = w.engine("state");
    assert_eq!(w.import(&e), Imported::Ok);
    let row = wait(&e, |r| r.live.phase == Phase::Stopped);
    assert_eq!((row.live.have, row.live.total, row.rec.done), (PIECE as u64 * 5, PIECE as u64 * 5, true));
    assert_eq!(row.rec.label, "Jogos");
    // Verificar e importar não criam nada.
    assert!(!w.p("dl/Outro Nome/sub").exists());

    // Marcar o arquivo que faltava e baixar só ele.
    let seed_dir = w.p("seed/Pacote");
    for (n, d) in &files { put(&seed_dir.join(n), d); }
    let seed = w.seed(&t);
    let hash = row.rec.hash.clone();
    e.select_file(&hash, at("sub/b.bin"), true);
    wait(&e, |r| r.live.total == PIECE as u64 * 7);
    e.start(&hash);
    wait(&e, |r| r.rec.done && r.live.have == PIECE as u64 * 7);
    assert_eq!(std::fs::read(w.p("dl/Outro Nome/sub/b.bin")).unwrap(), files[1].1);

    e.move_to(&hash, &w.p("novo lugar"));
    wait(&e, |r| r.rec.save_dir.ends_with("novo lugar") && r.live.phase == Phase::Live);
    assert!(w.p("novo lugar/Outro Nome/sub/b.bin").exists() && !w.p("dl/Outro Nome").exists());
    e.recheck(&hash);
    std::thread::sleep(Duration::from_millis(900));
    wait(&e, |r| r.live.phase == Phase::Live && r.live.have == PIECE as u64 * 7);

    std::fs::write(w.p("novo lugar/Outro Nome/meu.txt"), "x").unwrap();
    e.remove(&hash, true);
    let end = Instant::now();
    while w.p("longe.bin").exists() || w.p("novo lugar/Outro Nome/sub").exists() {
        assert!(end.elapsed().as_secs() < 10);
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(w.p("novo lugar/Outro Nome/meu.txt").exists(), "apagou arquivo que não é do torrent");
    e.close().unwrap();
    seed.close().unwrap();
    assert_eq!(std::fs::read_dir(w.p("state/torrents")).unwrap().count(), 0);
}

#[test]
fn missing_disk_never_restarts_and_comes_back() {
    let w = World::new();
    put(&w.p("orig/x.bin"), &random(PIECE * 4));
    let t = torrent(&w.p("orig/x.bin"), &w.tracker);
    w.resume(&t, &w.p("hd/x.bin"), true, &[0xf], &[]);
    let e = w.engine("state");
    assert_eq!(w.import(&e), Imported::NoData);
    wait(&e, |r| r.live.phase == Phase::Missing);
    assert!(!w.p("hd").exists());
    std::fs::rename(w.p("orig"), w.p("hd")).unwrap(); // conectou o disco
    wait(&e, |r| r.live.phase == Phase::Live && r.rec.done);
    e.close().unwrap();
    std::fs::rename(w.p("hd"), w.p("outro")).unwrap();
    let e = w.engine("state");
    let row = wait(&e, |r| r.live.phase == Phase::Missing);
    assert!(!w.p("hd").exists());
    e.relocate(&row.rec.hash, &w.p("outro"));
    wait(&e, |r| r.live.phase == Phase::Live && r.rec.done);
    e.close().unwrap();
}

#[test]
fn corrupt_piece_and_stop_start() {
    let w = World::new();
    let mut data = random(PIECE * 8);
    put(&w.p("seed/c.bin"), &data);
    let t = torrent(&w.p("seed/c.bin"), &w.tracker);
    let good = data.clone();
    data[PIECE * 3 + 5] ^= 0xff;
    put(&w.p("dl/c.bin"), &data);
    w.resume(&t, &w.p("dl/c.bin"), false, &[0xff], &[]);
    let e = w.engine("state");
    w.import(&e);
    let row = wait(&e, |r| r.live.phase == Phase::Stopped);
    assert_eq!(row.live.have, PIECE as u64 * 7);
    let seed = w.seed(&t);
    e.start(&row.rec.hash);
    wait(&e, |r| r.rec.done);
    e.stop(&row.rec.hash);
    wait(&e, |r| r.live.phase == Phase::Stopped);
    e.close().unwrap();
    assert_eq!(std::fs::read(w.p("dl/c.bin")).unwrap(), good);
    let e = w.engine("state");
    assert!(wait(&e, |r| r.live.phase == Phase::Stopped).rec.done);
    e.close().unwrap();
    seed.close().unwrap();
}

#[test]
fn magnet_downloads_everything() {
    let w = World::new();
    let data = random(PIECE * 6 + 10);
    put(&w.p("seed/m.bin"), &data);
    let t = torrent(&w.p("seed/m.bin"), &w.tracker);
    let seed = w.seed(&t);
    let hash = parse_torrent(&t).unwrap().hash;
    let e = w.engine("state");
    let url = format!("magnet:?xt=urn:btih:{hash}&dn=m&tr={}", encode(&w.tracker));
    e.add_magnet(&url, &w.p("novo"), true).unwrap();
    assert!(e.add_magnet(&url, &w.p("novo"), true).is_err());
    wait(&e, |r| r.rec.done);
    e.close().unwrap();
    seed.close().unwrap();
    assert_eq!(std::fs::read(w.p("novo/m.bin")).unwrap(), data);
}

#[test]
fn queue_limit_is_respected() {
    let w = World::new();
    let e = w.engine("state");
    let mut c = e.config();
    c.active_downloads = 1;
    e.set_config(c).unwrap();
    for i in 0..3 {
        put(&w.p(&format!("s/{i}.bin")), &random(PIECE * 2));
        let p = parse_torrent(&torrent(&w.p(&format!("s/{i}.bin")), &w.tracker)).unwrap();
        e.add_torrent(&p, &w.p("dl"), &[], true).unwrap();
    }
    std::thread::sleep(Duration::from_secs(3));
    let phases: Vec<_> = e.rows().iter().map(|r| r.live.phase).collect();
    assert_eq!(phases, [Phase::Live, Phase::Queued, Phase::Queued]);
    e.close().unwrap();
}

#[test]
fn damaged_files() {
    let w = World::new();
    w.resume(b"lixo", &w.p("z"), true, &[1], &[]);
    std::fs::rename(w.ut.join("resume.dat"), w.ut.join("resume.dat.old")).unwrap();
    std::fs::write(w.ut.join("resume.dat"), b"d3:abc").unwrap();
    put(&w.p("state/lista.json"), b"{quebrado");
    let e = w.engine("state");
    assert!(matches!(w.import(&e), Imported::Failed(_)));
    assert!(e.take_events()[0].contains("danificada"));
    e.close().unwrap();
    std::fs::remove_file(w.ut.join("resume.dat.old")).unwrap();
    assert!(utorrent::load_entries(&w.ut).is_err());
    for bad in [&b"i"[..], b"l", b"99999999999:a", b"d1:a", b"", b"x"] {
        assert!(utorrent::bdecode(bad).is_err());
    }
    assert_eq!(sanitize("a:b?."), "a_b_");
    assert_eq!(sanitize("CON.txt"), "_CON.txt");
}

/// Não é teste: monta uma pasta do uTorrent de demonstração e semeia por um tempo.
/// DEMO=pasta real, DEMO_WIN=como o programa testado vê essa pasta.
#[test]
#[ignore]
fn demo() {
    let root = PathBuf::from(std::env::var("DEMO").unwrap());
    let win = std::env::var("DEMO_WIN").unwrap();
    let peer = Arc::new(Mutex::new(None));
    let url = tracker(peer.clone());
    let seed = Engine::new(root.join("seed_state"), true).unwrap();
    seed.set_config(Config { upload_kb: 900, ..Config::default() }).unwrap();
    std::fs::create_dir_all(root.join("uTorrent")).unwrap();
    let mut resume = b"d".to_vec();
    // nome, partes, partes prontas, ativo, rótulo, arquivo existe, .!ut
    for (name, n, have, on, tag, exists, ut) in [
        ("Curso de Fotografia.mp4", 2000usize, 900usize, 2, "Cursos", true, true),
        ("Disco desligado.iso", 40, 40, 2, "", false, false),
        ("Documentário com um nome bem comprido para testar o corte do texto na lista e no painel de detalhes.mkv", 300, 120, 0, "", true, false),
        ("ubuntu-24.04-desktop-amd64.iso", 500, 500, 2, "Linux", true, false),
    ] {
        let data = random(PIECE * n);
        put(&root.join("seed").join(name), &data);
        let t = torrent(&root.join("seed").join(name), &url);
        std::fs::write(root.join("uTorrent").join(format!("{name}.torrent")), &t).unwrap();
        if exists {
            let mut part = vec![0; data.len()];
            part[..PIECE * have].copy_from_slice(&data[..PIECE * have]);
            put(&root.join("dl").join(format!("{name}{}", if ut { ".!ut" } else { "" })), &part);
        }
        seed.add_torrent(&parse_torrent(&t).unwrap(), &root.join("seed"), &[], true).unwrap();
        resume.extend(b(format!("{name}.torrent")));
        resume.extend([b"d".to_vec(), b("caption"), b(name), b("have"), b(vec![0xff; have / 8]), b("label"), b(tag),
            b("path"), b(format!("{win}/dl/{name}").replace('/', if win.starts_with('/') { "/" } else { "\\" })), b("started"), format!("i{on}e").into_bytes(), b"e".to_vec()].concat());
    }
    resume.push(b'e');
    std::fs::write(root.join("uTorrent/resume.dat"), resume).unwrap();
    *peer.lock() = seed.listen_addr();
    std::fs::write(root.join("pronto"), "").unwrap();
    std::thread::sleep(Duration::from_secs(std::env::var("DEMO_SECS").unwrap().parse().unwrap()));
    seed.close().unwrap();
}

#[test]
fn status_da_bandeja() {
    use crate::engine::{Phase, Rec, Row, Snapshot};
    let row = |name: &str, phase, done, have, down| Row {
        rec: Rec { name: name.into(), done, ..Default::default() },
        live: Snapshot { phase, have, total: 200, down, ..Default::default() },
        error: None,
    };
    let mut rows = vec![row("a", Phase::Live, false, 100, 2048), row("b", Phase::Live, true, 200, 0), row("c", Phase::Stopped, false, 0, 0)];
    let s = crate::ui::tray_status(&rows);
    assert_eq!(s.len(), 4);
    assert_eq!(s[0], "1 baixando, 1 enviando");
    assert_eq!(s[1], "Download: 2,0 KB/s");
    assert!(s[3].ends_with("  a") && s[3].contains("50"), "{}", s[3]);
    rows.extend((0..6).map(|_| row(&"ã".repeat(60), Phase::Live, false, 1, 0)));
    let s = crate::ui::tray_status(&rows);
    assert_eq!(s.last().unwrap(), "e mais 2");
    assert!(s[4].ends_with('…'));
}

#[test]
fn links_copiados() {
    use crate::ui::magnet_lines;
    assert_eq!(magnet_lines(" magnet:?xt=a \r\n\r\nMAGNET:?xt=b\n"), ["magnet:?xt=a", "MAGNET:?xt=b"]);
    for t in ["", "ola", "veja magnet:?xt=a", "magnet:?xt=a\nsenha", "çãçãçãçã"] {
        assert!(magnet_lines(t).is_empty(), "{t}");
    }
}
