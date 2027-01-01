//! Iniciar com o Windows, pela lista de programas de inicialização do usuário (não exige administrador).

/// Argumento com que o Windows abre o programa: direto na bandeja, sem mostrar a janela.
pub const HIDDEN: &str = "--bandeja";

#[cfg(not(windows))]
pub fn enabled() -> bool { false }
#[cfg(not(windows))]
pub fn set(_: bool) -> std::io::Result<()> { Ok(()) }
#[cfg(not(windows))]
pub fn refresh() {}

#[cfg(windows)]
pub use win::*;

#[cfg(windows)]
mod win {
    use std::{io, ptr::null_mut};

    use windows_sys::Win32::{Foundation::ERROR_FILE_NOT_FOUND, System::Registry::*};

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    /// Onde o Gerenciador de Tarefas anota o que o usuário desativou: primeiro byte ímpar.
    const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
    const NAME: &str = "ClienteTorrent";

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    fn check(code: u32) -> io::Result<()> {
        if code == 0 { Ok(()) } else { Err(io::Error::from_raw_os_error(code as i32)) }
    }

    fn read(key: &str, kind: u32) -> Option<Vec<u8>> {
        let mut buf = vec![0u8; 4096];
        let mut len = buf.len() as u32;
        let code = unsafe {
            RegGetValueW(HKEY_CURRENT_USER, wide(key).as_ptr(), wide(NAME).as_ptr(), kind, null_mut(), buf.as_mut_ptr().cast(), &mut len)
        };
        (code == 0).then(|| { buf.truncate(len as usize); buf })
    }

    fn delete(key: &str) -> io::Result<()> {
        match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, wide(key).as_ptr(), wide(NAME).as_ptr()) } {
            ERROR_FILE_NOT_FOUND => Ok(()),
            code => check(code),
        }
    }

    fn command() -> io::Result<Vec<u16>> {
        Ok(wide(&format!("\"{}\" {}", std::env::current_exe()?.display(), super::HIDDEN)))
    }

    fn write() -> io::Result<()> {
        let v = command()?;
        check(unsafe {
            RegSetKeyValueW(HKEY_CURRENT_USER, wide(RUN).as_ptr(), wide(NAME).as_ptr(), REG_SZ, v.as_ptr().cast(), (v.len() * 2) as u32)
        })
    }

    pub fn enabled() -> bool {
        read(RUN, RRF_RT_REG_SZ).is_some()
            && read(APPROVED, RRF_RT_REG_BINARY).is_none_or(|v| v.first().is_none_or(|b| b & 1 == 0))
    }

    pub fn set(on: bool) -> io::Result<()> {
        if on {
            write()?;
            delete(APPROVED)
        } else {
            delete(RUN)
        }
    }

    /// Se o .exe mudou de pasta, corrige o endereço anotado no Windows.
    pub fn refresh() {
        let Some(old) = read(RUN, RRF_RT_REG_SZ) else { return };
        let same = command().is_ok_and(|v| v.iter().flat_map(|c| c.to_le_bytes()).eq(old.iter().copied()));
        if !same && let Err(e) = write() {
            crate::log(&format!("ao atualizar o início com o Windows: {e}"));
        }
    }
}
