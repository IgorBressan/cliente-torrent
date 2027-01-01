//! Acesso mínimo ao registro do usuário atual (HKEY_CURRENT_USER).
use std::{io, ptr::null_mut};

use windows_sys::Win32::{Foundation::ERROR_FILE_NOT_FOUND, System::Registry::*};

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn check(code: u32) -> io::Result<()> {
    if code == 0 { Ok(()) } else { Err(io::Error::from_raw_os_error(code as i32)) }
}

fn absent_is_ok(code: u32) -> io::Result<()> {
    if code == ERROR_FILE_NOT_FOUND { Ok(()) } else { check(code) }
}

fn read(key: &str, name: &str, kind: u32) -> Option<Vec<u8>> {
    let mut buf = vec![0u8; 65536];
    let mut len = buf.len() as u32;
    let code = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, wide(key).as_ptr(), wide(name).as_ptr(), kind, null_mut(), buf.as_mut_ptr().cast(), &mut len)
    };
    (code == 0).then(|| { buf.truncate(len as usize); buf })
}

/// `name` vazio é o valor padrão da chave.
pub fn text(key: &str, name: &str) -> Option<String> {
    let b = read(key, name, RRF_RT_REG_SZ)?;
    let w: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
    Some(String::from_utf16_lossy(&w))
}

pub fn binary(key: &str, name: &str) -> Option<Vec<u8>> {
    read(key, name, RRF_RT_REG_BINARY)
}

pub fn set_text(key: &str, name: &str, value: &str) -> io::Result<()> {
    let v = wide(value);
    check(unsafe {
        RegSetKeyValueW(HKEY_CURRENT_USER, wide(key).as_ptr(), wide(name).as_ptr(), REG_SZ, v.as_ptr().cast(), (v.len() * 2) as u32)
    })
}

pub fn delete(key: &str, name: &str) -> io::Result<()> {
    absent_is_ok(unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, wide(key).as_ptr(), wide(name).as_ptr()) })
}

/// Apaga a chave e tudo o que há dentro dela.
pub fn delete_tree(key: &str) -> io::Result<()> {
    assert!(key.matches('\\').count() >= 1, "chave ampla demais");
    absent_is_ok(unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide(key).as_ptr()) })
}
