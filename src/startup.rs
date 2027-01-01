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
    use std::io;

    use crate::registry as reg;

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    /// Onde o Gerenciador de Tarefas anota o que o usuário desativou: primeiro byte ímpar.
    const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
    const NAME: &str = "ClienteTorrent";

    fn command() -> io::Result<String> {
        Ok(format!("\"{}\" {}", std::env::current_exe()?.display(), super::HIDDEN))
    }

    pub fn enabled() -> bool {
        reg::text(RUN, NAME).is_some()
            && reg::binary(APPROVED, NAME).is_none_or(|v| v.first().is_none_or(|b| b & 1 == 0))
    }

    pub fn set(on: bool) -> io::Result<()> {
        if on {
            reg::set_text(RUN, NAME, &command()?)?;
            reg::delete(APPROVED, NAME)
        } else {
            reg::delete(RUN, NAME)
        }
    }

    /// Se o .exe mudou de pasta, corrige o endereço anotado no Windows.
    pub fn refresh() {
        let Some(old) = reg::text(RUN, NAME) else { return };
        if let Err(e) = command().and_then(|new| if new == old { Ok(()) } else { reg::set_text(RUN, NAME, &new) }) {
            crate::log(&format!("ao atualizar o início com o Windows: {e}"));
        }
    }
}
