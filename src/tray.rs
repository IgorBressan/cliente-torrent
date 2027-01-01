//! Ícone perto do relógio. No Windows vive em uma linha de execução própria, com uma janela invisível;
//! nos outros sistemas não existe e fechar a janela encerra o programa.

#[cfg(windows)]
pub use win::*;
#[cfg(not(windows))]
pub use none::*;

#[cfg(not(windows))]
mod none {
    pub fn start(_: &eframe::egui::Context) {}
    pub fn active() -> bool { false }
    pub fn take_show() -> bool { false }
    pub fn take_quit() -> bool { false }
    pub fn status(_: &[String]) {}
    pub fn notice(_: &str) {}
    pub fn remove() {}
    pub fn finished() {}
    pub fn allow_front() {}
    pub fn watch(_: bool) {}
    pub fn take_copied() -> Vec<String> { vec![] }
}

#[cfg(windows)]
mod win {
    use std::{
        ptr::{null, null_mut},
        sync::{OnceLock, atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering::SeqCst}},
        time::{Duration, Instant},
    };

    use eframe::egui::Context;
    use parking_lot::Mutex;
    use windows_sys::Win32::{
        Foundation::{HGLOBAL, HWND, LPARAM, LRESULT, POINT, WPARAM},
        System::{
            DataExchange::{AddClipboardFormatListener, CloseClipboard, GetClipboardData, OpenClipboard},
            LibraryLoader::GetModuleHandleW,
            Memory::{GlobalLock, GlobalSize, GlobalUnlock},
            Ole::CF_UNICODETEXT,
        },
        UI::{Shell::*, WindowsAndMessaging::*},
    };

    const CALLBACK: u32 = WM_APP + 1;
    const OPEN: usize = 1;
    const QUIT: usize = 2;

    static CTX: OnceLock<Context> = OnceLock::new();
    static WINDOW: AtomicPtr<core::ffi::c_void> = AtomicPtr::new(null_mut());
    static ACTIVE: AtomicBool = AtomicBool::new(false);
    static STATUS: Mutex<Vec<String>> = Mutex::new(vec![]);
    static SHOW: AtomicBool = AtomicBool::new(false);
    static LEAVE: AtomicBool = AtomicBool::new(false);
    static FINISHED: AtomicBool = AtomicBool::new(false);
    /// Vigiar a área de transferência. Desligado, nada do que é copiado chega a ser lido.
    static WATCH: AtomicBool = AtomicBool::new(false);
    static COPIED: Mutex<Vec<String>> = Mutex::new(vec![]);
    /// Aviso do Windows de que a barra de tarefas foi recriada (o Explorer reiniciou).
    static RECREATED: AtomicU32 = AtomicU32::new(0);

    /// O texto copiado, se for curto e começar como um link magnet.
    unsafe fn clipboard(window: HWND) -> Option<String> {
        unsafe {
            // Copiado neste programa ("Copiar link magnet"): não oferece de volta.
            let mut process = 0;
            GetWindowThreadProcessId(GetForegroundWindow(), &mut process);
            if process == std::process::id() { return None; }
            // Quem copiou pode ainda estar com a área de transferência aberta.
            if !(0..10).any(|_| OpenClipboard(window) != 0 || { std::thread::sleep(Duration::from_millis(20)); false }) { return None; }
            let data = GetClipboardData(CF_UNICODETEXT as u32) as HGLOBAL;
            let mut text = None;
            if !data.is_null() {
                let p = GlobalLock(data) as *const u16;
                if !p.is_null() {
                    let all = std::slice::from_raw_parts(p, (GlobalSize(data) / 2).min(65536));
                    let end = all.iter().position(|c| *c == 0).unwrap_or(0);
                    text = Some(String::from_utf16_lossy(&all[..end]));
                    GlobalUnlock(data);
                }
            }
            CloseClipboard();
            text.filter(|t| t.trim_start().get(..8).is_some_and(|s| s.eq_ignore_ascii_case("magnet:?")))
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    fn put(to: &mut [u16], text: &str) {
        let mut at = 0;
        for c in text.chars() {
            if at + c.len_utf16() >= to.len() { break; }
            at += c.encode_utf16(&mut to[at..]).len();
        }
        to[at] = 0;
    }

    fn data(window: HWND, flags: u32) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: window, uID: 1, uFlags: flags, ..Default::default()
        }
    }

    fn ask(flag: &AtomicBool) {
        flag.store(true, SeqCst);
        if let Some(c) = CTX.get() { c.request_repaint(); }
    }

    unsafe fn add(window: HWND) {
        unsafe {
            let mut d = data(window, NIF_MESSAGE | NIF_ICON | NIF_TIP);
            d.uCallbackMessage = CALLBACK;
            // 1 é o ícone que o build.rs grava no executável.
            d.hIcon = LoadImageW(GetModuleHandleW(null()), 1 as _, IMAGE_ICON,
                GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON), LR_SHARED);
            put(&mut d.szTip, crate::ui::APP);
            ACTIVE.store(Shell_NotifyIconW(NIM_ADD, &d) != 0, SeqCst);
        }
    }

    unsafe fn menu(window: HWND) {
        unsafe {
            let m = CreatePopupMenu();
            for line in STATUS.lock().iter() {
                AppendMenuW(m, MF_STRING | MF_GRAYED, 0, wide(&line.replace('&', "&&")).as_ptr());
            }
            AppendMenuW(m, MF_SEPARATOR, 0, null());
            AppendMenuW(m, MF_STRING, OPEN, wide(&format!("Abrir {}", crate::ui::APP)).as_ptr());
            AppendMenuW(m, MF_SEPARATOR, 0, null());
            AppendMenuW(m, MF_STRING, QUIT, wide("Sair").as_ptr());
            SetMenuDefaultItem(m, OPEN as u32, 0);
            let mut p = POINT::default();
            GetCursorPos(&mut p);
            SetForegroundWindow(window); // sem isto o menu não some ao clicar fora
            let chosen = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, p.x, p.y, 0, window, null());
            PostMessageW(window, WM_NULL, 0, 0);
            DestroyMenu(m);
            match chosen as usize {
                OPEN => ask(&SHOW),
                QUIT => ask(&LEAVE),
                _ => {}
            }
        }
    }

    unsafe extern "system" fn procedure(window: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        unsafe {
            match msg {
                CALLBACK => match l as u32 {
                    WM_LBUTTONUP | NIN_BALLOONUSERCLICK => ask(&SHOW),
                    WM_RBUTTONUP => menu(window),
                    _ => {}
                },
                WM_CLIPBOARDUPDATE => if WATCH.load(SeqCst) && let Some(t) = clipboard(window) {
                    COPIED.lock().push(t);
                    if let Some(c) = CTX.get() { c.request_repaint(); }
                },
                // Pedido externo para encerrar o programa (taskkill, instaladores).
                WM_CLOSE => ask(&LEAVE),
                // O Windows está desligando: segura um instante para dar tempo de salvar.
                WM_ENDSESSION if w != 0 => {
                    ask(&LEAVE);
                    let start = Instant::now();
                    while !FINISHED.load(SeqCst) && start.elapsed() < Duration::from_millis(4500) {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                }
                _ if msg != 0 && msg == RECREATED.load(SeqCst) => add(window),
                _ => return DefWindowProcW(window, msg, w, l),
            }
            0
        }
    }

    pub fn start(ctx: &Context) {
        if CTX.set(ctx.clone()).is_err() { return; }
        std::thread::spawn(|| unsafe {
            let class = wide("ClienteTorrentBandeja");
            let instance = GetModuleHandleW(null());
            RECREATED.store(RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()), SeqCst);
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(procedure), hInstance: instance, lpszClassName: class.as_ptr(), ..Default::default()
            });
            let window = CreateWindowExW(WS_EX_TOOLWINDOW, class.as_ptr(), class.as_ptr(), WS_POPUP, 0, 0, 0, 0,
                null_mut(), null_mut(), instance, null());
            if window.is_null() {
                return crate::log("não consegui criar o ícone da bandeja");
            }
            WINDOW.store(window, SeqCst);
            add(window);
            AddClipboardFormatListener(window);
            let mut m = MSG::default();
            while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
                DispatchMessageW(&m);
            }
        });
    }

    /// O ícone está mesmo na bandeja? Sem ele, esconder a janela deixaria o programa inacessível.
    pub fn active() -> bool { ACTIVE.load(SeqCst) }
    pub fn take_show() -> bool { SHOW.swap(false, SeqCst) }
    pub fn take_quit() -> bool { LEAVE.swap(false, SeqCst) }
    /// Deixa o programa já aberto vir para a frente desta segunda abertura.
    pub fn allow_front() { unsafe { AllowSetForegroundWindow(ASFW_ANY); } }
    pub fn watch(on: bool) { WATCH.store(on, SeqCst); }
    pub fn take_copied() -> Vec<String> { std::mem::take(&mut *COPIED.lock()) }
    pub fn finished() { FINISHED.store(true, SeqCst) }

    pub fn status(lines: &[String]) {
        *STATUS.lock() = lines.to_vec();
        if !active() { return; }
        let mut d = data(WINDOW.load(SeqCst), NIF_TIP);
        put(&mut d.szTip, &format!("{}\n{}", crate::ui::APP, lines[..lines.len().min(3)].join("\n")));
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &d); }
    }

    pub fn notice(text: &str) {
        let mut d = data(WINDOW.load(SeqCst), NIF_INFO);
        d.dwInfoFlags = NIIF_INFO;
        put(&mut d.szInfoTitle, crate::ui::APP);
        put(&mut d.szInfo, text);
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &d); }
    }

    pub fn remove() {
        if ACTIVE.swap(false, SeqCst) {
            unsafe { Shell_NotifyIconW(NIM_DELETE, &data(WINDOW.load(SeqCst), 0)); }
        }
    }
}
