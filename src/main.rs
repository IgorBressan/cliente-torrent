#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")] // sem janela preta

mod engine;
mod magnet;
#[cfg(windows)]
mod registry;
mod startup;
mod storage;
mod tray;
mod ui;
mod utorrent;

use std::{io::Write, path::PathBuf, process::ExitCode};

use eframe::egui;

/// Arquivo por onde uma segunda abertura entrega seus pedidos à primeira.
pub const INBOX: &str = "abrir.txt";

fn state_dir() -> PathBuf {
    std::env::var_os("CLIENTE_TORRENT_PASTA").map(PathBuf::from).unwrap_or_else(engine::default_dir)
}

pub fn log(text: &str) {
    let dir = state_dir();
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("erro.log")) {
        let _ = writeln!(f, "[{}] {text}", engine::now());
    }
}

fn fatal(text: &str) -> ExitCode {
    log(text);
    eprintln!("{text}");
    if std::env::var_os("CLIENTE_TORRENT_SEM_AVISO").is_none() {
        rfd::MessageDialog::new().set_level(rfd::MessageLevel::Error).set_title(ui::APP)
            .set_description(format!("{text}\n\nDetalhes em {}", state_dir().join("erro.log").display())).show();
    }
    ExitCode::FAILURE
}

fn icon() -> egui::IconData {
    let rgba = include_bytes!("../assets/icon.rgba").to_vec();
    egui::IconData { rgba, width: 64, height: 64 }
}

fn run(renderer: eframe::Renderer, args: Vec<String>, dir: PathBuf, hidden: bool) -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title(ui::APP).with_app_id("cliente-torrent")
            .with_inner_size([1120.0, 740.0]).with_min_inner_size([860.0, 520.0]).with_icon(icon())
            .with_active(!hidden),
        renderer,
        centered: true,
        ..Default::default()
    };
    eframe::run_native(ui::APP, options, Box::new(move |cc| {
        ui::setup(&cc.egui_ctx);
        let engine = engine::Engine::new(dir, false).map_err(|e| format!("{e:#}"))?;
        startup::refresh();
        magnet::refresh();
        tray::start(&cc.egui_ctx);
        Ok(Box::new(ui::App::new(engine, args, hidden)))
    }))
}

fn main() -> ExitCode {
    std::panic::set_hook(Box::new(|info| log(&format!("falha interna: {info}"))));
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let second_try = args.iter().position(|a| a == "--opengl").map(|i| args.remove(i)).is_some();
    let hidden = args.iter().position(|a| a == startup::HIDDEN).map(|i| args.remove(i)).is_some();
    let args: Vec<String> = args.into_iter().map(|a| {
        if a.to_lowercase().starts_with("magnet:") { a }
        else { std::path::absolute(&a).map(|p| p.to_string_lossy().into_owned()).unwrap_or(a) }
    }).collect();

    let dir = state_dir();
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return fatal(&format!("Não consegui criar a pasta {}: {e}", dir.display()));
    }
    let lock = match std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join("aberto.lock")) {
        Ok(f) => f,
        Err(e) => return fatal(&format!("Não consegui usar a pasta {}: {e}", dir.display())),
    };
    if matches!(lock.try_lock(), Err(std::fs::TryLockError::WouldBlock)) {
        if hidden { return ExitCode::SUCCESS; } // já está aberto; nada a mostrar
        tray::allow_front();
        // Acrescenta: dois links clicados em seguida não podem apagar um ao outro.
        let sent = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(INBOX))
            .and_then(|mut f| f.write_all((args.join("\n") + "\n").as_bytes()));
        if let Err(e) = sent {
            return fatal(&format!("O programa já está aberto, mas não consegui entregar o pedido a ele: {e}"));
        }
        return ExitCode::SUCCESS;
    }
    let _ = std::fs::remove_file(dir.join(INBOX));

    let renderer = if second_try { eframe::Renderer::Glow } else { eframe::Renderer::Wgpu };
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(renderer, args.clone(), dir.clone(), hidden))) {
        Ok(Ok(())) => ExitCode::SUCCESS,
        // Placa de vídeo sem suporte: tenta de novo com OpenGL, em outro processo.
        Ok(Err(eframe::Error::Wgpu(e))) if !second_try => {
            log(&format!("DirectX/Vulkan indisponível ({e}); tentando OpenGL"));
            drop(lock);
            match std::env::current_exe().and_then(|exe| {
                std::process::Command::new(exe).arg("--opengl").args(hidden.then_some(startup::HIDDEN)).args(&args).spawn()
            }) {
                Ok(_) => ExitCode::SUCCESS,
                Err(e) => fatal(&format!("Não consegui abrir a janela: {e}")),
            }
        }
        Ok(Err(e)) => fatal(&format!("Não consegui abrir o programa: {e}")),
        Err(_) => fatal("O programa encontrou uma falha interna."),
    }
}
