use std::collections::HashMap;

use windows::core::{w, PCWSTR};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE,
    REG_SZ,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::inventory::{self, icons, Inventory};
use crate::registry::HKEY_CURRENT_USER;

#[tauri::command]
pub async fn list_programs() -> Result<Inventory, String> {
    tauri::async_runtime::spawn_blocking(inventory::collect)
        .await
        .map_err(|e| format!("Inventaire interrompu : {e}"))?
}

#[tauri::command]
pub async fn load_icons(items: Vec<icons::IconQuery>) -> Result<HashMap<String, String>, String> {
    tauri::async_runtime::spawn_blocking(move || icons::load(items))
        .await
        .map_err(|e| format!("Extraction des icônes interrompue : {e}"))?
}

/// Ouvre regedit sur une clé, via le mécanisme LastKey de regedit lui-même.
#[tauri::command]
pub async fn open_registry_key(key: String) -> Result<(), String> {
    if !key.starts_with(r"HKEY_LOCAL_MACHINE\") && !key.starts_with(r"HKEY_CURRENT_USER\") {
        return Err("Clé hors périmètre.".to_string());
    }
    tauri::async_runtime::spawn_blocking(move || {
        set_regedit_last_key(&format!(r"Ordinateur\{key}"))
            .or_else(|_| set_regedit_last_key(&format!(r"Computer\{key}")))?;
        let launched = unsafe {
            ShellExecuteW(None, w!("open"), w!("regedit.exe"), None, None, SW_SHOWNORMAL)
        };
        if launched.0 as isize <= 32 {
            return Err("Regedit n'a pas pu être ouvert (élévation refusée ?).".to_string());
        }
        Ok(())
    })
    .await
    .map_err(|e| format!("Ouverture interrompue : {e}"))?
}

fn set_regedit_last_key(value: &str) -> Result<(), String> {
    const REGEDIT_SETTINGS: PCWSTR =
        w!(r"Software\Microsoft\Windows\CurrentVersion\Applets\Regedit");
    unsafe {
        let mut key = HKEY::default();
        let status = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            REGEDIT_SETTINGS,
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut key,
            None,
        );
        if status.is_err() {
            return Err("Impossible d'écrire la position regedit.".to_string());
        }
        let wide: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes: &[u8] = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
        let status = RegSetValueExW(key, w!("LastKey"), None, REG_SZ, Some(bytes));
        let _ = RegCloseKey(key);
        if status.is_err() {
            return Err("Impossible d'écrire la position regedit.".to_string());
        }
        Ok(())
    }
}
