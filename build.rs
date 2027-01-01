fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut r = winresource::WindowsResource::new();
        r.set_icon("assets/icon.ico");
        r.set("ProductName", "Cliente Torrent");
        r.set("FileDescription", "Cliente Torrent");
        r.compile().expect("recursos do Windows");
    }
}
