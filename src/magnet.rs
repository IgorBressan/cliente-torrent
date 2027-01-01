//! Abrir no programa os links magnet clicados no navegador. Tudo no registro do usuário, sem administrador.

#[cfg(not(windows))]
pub use none::*;
#[cfg(windows)]
pub use win::*;

#[cfg(not(windows))]
mod none {
    pub fn enabled() -> bool { false }
    pub fn is_default() -> bool { false }
    pub fn set(_: bool) -> std::io::Result<()> { Ok(()) }
    pub fn refresh() {}
    pub fn choose() {}
}

#[cfg(windows)]
mod win {
    use std::{io, ptr::{null, null_mut}};

    use windows_sys::Win32::UI::{Shell::*, WindowsAndMessaging::SW_SHOWNORMAL};

    use crate::registry::{self as reg, wide};

    const CLASS: &str = r"Software\Classes\ClienteTorrent.Magnet";
    const MAGNET: &str = r"Software\Classes\magnet";
    const OPEN: &str = r"shell\open\command";
    const OWN: &str = r"Software\ClienteTorrent";
    const REGISTERED: &str = r"Software\RegisteredApplications";
    /// O comando que cuidava dos links antes, para devolver ao desativar.
    const PREVIOUS: &str = "MagnetAnterior";

    fn command() -> io::Result<String> {
        Ok(format!("\"{}\" \"%1\"", std::env::current_exe()?.display()))
    }

    fn open(key: &str) -> String {
        format!(r"{key}\{OPEN}")
    }

    pub fn enabled() -> bool {
        reg::text(&open(CLASS), "").is_some()
    }

    /// É mesmo este programa que o Windows abre? A escolha do usuário nas Configurações do Windows vale mais.
    pub fn is_default() -> bool {
        let mut buf = [0u16; 2048];
        let mut len = buf.len() as u32;
        let code = unsafe {
            AssocQueryStringW(ASSOCF_NONE, ASSOCSTR_COMMAND, wide("magnet").as_ptr(), wide("open").as_ptr(), buf.as_mut_ptr(), &mut len)
        };
        let end = buf.iter().position(|c| *c == 0).unwrap_or(0);
        code == 0 && command().is_ok_and(|c| c.eq_ignore_ascii_case(&String::from_utf16_lossy(&buf[..end])))
    }

    pub fn set(on: bool) -> io::Result<()> {
        let ours = reg::text(&open(CLASS), "");
        let current = reg::text(&open(MAGNET), "");
        if on {
            let new = command()?;
            if let Some(c) = &current && *c != new && ours.as_ref() != Some(c) {
                reg::set_text(OWN, PREVIOUS, c)?;
            }
            let exe = std::env::current_exe()?.display().to_string();
            for (key, name) in [(CLASS, "Link magnet"), (MAGNET, "URL:magnet")] {
                reg::set_text(key, "", name)?;
                reg::set_text(key, "URL Protocol", "")?;
                reg::set_text(&open(key), "", &new)?;
            }
            reg::set_text(&format!(r"{CLASS}\DefaultIcon"), "", &format!("\"{exe}\",0"))?;
            // Faz o programa aparecer na tela de aplicativos padrão do Windows.
            let about = format!(r"{OWN}\Capabilities");
            reg::set_text(&about, "ApplicationName", crate::ui::APP)?;
            reg::set_text(&about, "ApplicationDescription", "Continua os downloads do uTorrent e gerencia novos")?;
            reg::set_text(&format!(r"{about}\URLAssociations"), "magnet", "ClienteTorrent.Magnet")?;
            reg::set_text(REGISTERED, crate::ui::APP, &about)?;
        } else {
            // Só mexe no que ainda é nosso: outro programa pode ter assumido os links.
            if current.is_some() && current == ours {
                match reg::text(OWN, PREVIOUS) {
                    Some(p) => reg::set_text(&open(MAGNET), "", &p)?,
                    None => reg::delete_tree(MAGNET)?,
                }
            }
            reg::delete(REGISTERED, crate::ui::APP)?;
            reg::delete_tree(CLASS)?;
            reg::delete_tree(OWN)?;
        }
        unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED as i32, SHCNF_IDLIST, null(), null()) };
        Ok(())
    }

    /// Se o .exe mudou de pasta, corrige o endereço, sem tomar os links de outro programa.
    pub fn refresh() {
        let Some(old) = reg::text(&open(CLASS), "") else { return };
        let fix = || {
            let new = command()?;
            if new == old { return Ok(()); }
            if reg::text(&open(MAGNET), "").as_ref() == Some(&old) {
                reg::set_text(&open(MAGNET), "", &new)?;
            }
            reg::set_text(&format!(r"{CLASS}\DefaultIcon"), "", &format!("\"{}\",0", std::env::current_exe()?.display()))?;
            reg::set_text(&open(CLASS), "", &new)
        };
        if let Err(e) = fix() {
            crate::log(&format!("ao atualizar os links magnet: {e}"));
        }
    }

    /// Abre a tela do Windows em que o usuário escolhe o programa padrão.
    pub fn choose() {
        let page = wide("ms-settings:defaultapps?registeredAppUser=Cliente%20Torrent");
        unsafe { ShellExecuteW(null_mut(), wide("open").as_ptr(), page.as_ptr(), null(), null(), SW_SHOWNORMAL) };
    }
}
