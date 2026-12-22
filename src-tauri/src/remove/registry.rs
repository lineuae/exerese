//! Les écritures registre de la phase 5. Le module `registry.rs` reste en
//! lecture seule ; ici vivent les opérations destructrices, chacune précédée de
//! sa sauvegarde .reg — jamais l'inverse.
//!
//! Une clé entière se sauvegarde par `reg.exe export` (l'outil canonique, qui
//! produit un fichier réimportable tel quel) ; une valeur isolée, que `reg
//! export` ne sait pas cibler, se sérialise à la main dans le même format v5.
//! La vue 64 bits suffit partout : les chemins d'affichage portent WOW6432Node
//! explicitement, donc ils retombent sur la clé physique exacte (piège 4).

use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteTreeW, RegDeleteValueW, RegOpenKeyExW, HKEY, KEY_SET_VALUE,
    KEY_WOW64_64KEY, REG_SAM_FLAGS, REG_VALUE_TYPE,
};

use super::OpError;
use crate::registry::{split_display, Key, View};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Exporte une clé et tout son sous-arbre en .reg avant sa suppression.
pub fn export_key(display: &str, dest: &Path) -> Result<(), OpError> {
    let out = reg()
        .args(["export", display])
        .arg(dest)
        .arg("/y")
        .output()
        .map_err(|e| OpError::other(format!("export .reg impossible : {e}")))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(OpError::other("la sauvegarde .reg a échoué, retrait annulé.".into()))
    }
}

/// Sauvegarde une valeur isolée dans un .reg minimal, resérialisée depuis son
/// type et ses octets bruts.
pub fn backup_value(display_key: &str, value_name: &str, dest: &Path) -> Result<(), OpError> {
    let (root, sub) = split_display(display_key).ok_or_else(|| OpError::other("clé hors périmètre.".into()))?;
    let (kind, data) = Key::open(root, sub, View::Force64)
        .and_then(|k| k.raw_value(value_name))
        .ok_or_else(|| OpError::other("valeur illisible, retrait annulé.".into()))?;
    let text = value_reg(display_key, value_name, kind, &data);
    let bytes = utf16le_with_bom(&text);
    std::fs::write(dest, bytes).map_err(|e| OpError::other(format!("écriture .reg : {e}")))
}

/// Supprime une clé et son sous-arbre. `RegDeleteTreeW` sur la ruche prédéfinie :
/// le processus étant 64 bits, la vue par défaut est la vue 64 bits, et les
/// chemins WOW6432Node sont physiques — la suppression frappe la bonne clé.
pub fn delete_key(display: &str) -> Result<(), OpError> {
    let (root, sub) = split_display(display).ok_or_else(|| OpError::other("clé hors périmètre.".into()))?;
    let wsub = wide(sub);
    let status = unsafe { RegDeleteTreeW(root, PCWSTR(wsub.as_ptr())) };
    win_result(status.0, "suppression de la clé")
}

pub fn delete_value(display_key: &str, value_name: &str) -> Result<(), OpError> {
    let (root, sub) = split_display(display_key).ok_or_else(|| OpError::other("clé hors périmètre.".into()))?;
    let sub_w = wide(sub);
    let mut key = HKEY::default();
    let sam = REG_SAM_FLAGS(KEY_SET_VALUE.0 | KEY_WOW64_64KEY.0);
    let opened = unsafe { RegOpenKeyExW(root, PCWSTR(sub_w.as_ptr()), Some(0), sam, &mut key) };
    win_result(opened.0, "ouverture de la clé")?;
    let name_w = wide(value_name);
    let deleted = unsafe { RegDeleteValueW(key, PCWSTR(name_w.as_ptr())) };
    unsafe {
        let _ = RegCloseKey(key);
    }
    win_result(deleted.0, "suppression de la valeur")
}

/// Réimporte un .reg sauvegardé — le retour arrière du registre (annulation).
pub fn import(reg_file: &Path) -> Result<(), OpError> {
    let out = reg()
        .arg("import")
        .arg(reg_file)
        .output()
        .map_err(|e| OpError::other(format!("import .reg impossible : {e}")))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(OpError::other("l'import .reg a échoué.".into()))
    }
}

fn win_result(code: u32, what: &str) -> Result<(), OpError> {
    if code == ERROR_SUCCESS.0 {
        Ok(())
    } else if code == ERROR_ACCESS_DENIED.0 {
        Err(OpError::denied())
    } else {
        Err(OpError::other(format!("{what} : erreur système {code}.")))
    }
}

fn reg() -> Command {
    let path = std::env::var("SystemRoot")
        .map(|r| format!(r"{r}\System32\reg.exe"))
        .unwrap_or_else(|_| "reg.exe".to_string());
    let mut cmd = Command::new(path);
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Le corps d'un .reg d'une seule valeur : en-tête v5, la clé entre crochets,
/// puis la valeur sérialisée selon son type.
fn value_reg(display_key: &str, value_name: &str, kind: REG_VALUE_TYPE, data: &[u8]) -> String {
    format!(
        "Windows Registry Editor Version 5.00\r\n\r\n[{display_key}]\r\n{}\r\n",
        value_line(value_name, kind, data)
    )
}

/// `"nom"=…` au format .reg. Les types courants (chaîne, dword) prennent leur
/// forme lisible ; tout le reste passe par `hex(type):`, que reg import relit
/// fidèlement.
fn value_line(name: &str, kind: REG_VALUE_TYPE, data: &[u8]) -> String {
    const REG_SZ: u32 = 1;
    const REG_BINARY: u32 = 3;
    const REG_DWORD: u32 = 4;
    let rhs = match kind.0 {
        REG_SZ => {
            let text = utf16_to_string(data);
            // Un caractère de contrôle (\r, \n…) est irreprésentable dans une chaîne
            // quotée du format .reg : repli sur hex(1), que reg import relit fidèlement.
            if text.chars().any(char::is_control) {
                format!("hex(1):{}", hex_bytes(data))
            } else {
                format!("\"{}\"", escape(&text))
            }
        }
        REG_DWORD if data.len() >= 4 => {
            format!("dword:{:08x}", u32::from_le_bytes([data[0], data[1], data[2], data[3]]))
        }
        REG_BINARY => format!("hex:{}", hex_bytes(data)),
        other => format!("hex({other:x}):{}", hex_bytes(data)),
    };
    format!("\"{}\"={rhs}", escape(name))
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn hex_bytes(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(",")
}

fn utf16_to_string(data: &[u8]) -> String {
    let units: Vec<u16> = data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&c| u16::from_le_bytes(c))
        .take_while(|&u| u != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

fn utf16le_with_bom(text: &str) -> Vec<u8> {
    let mut bytes = vec![0xFF, 0xFE];
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16le(s: &str) -> Vec<u8> {
        s.encode_utf16().flat_map(|u| u.to_le_bytes()).chain([0, 0]).collect()
    }

    #[test]
    fn value_line_string_est_echappee() {
        let data = utf16le(r#"C:\App\a.exe --run"#);
        let line = value_line("Launch", REG_VALUE_TYPE(1), &data);
        assert_eq!(line, r#""Launch"="C:\\App\\a.exe --run""#);
    }

    #[test]
    fn value_line_dword() {
        let line = value_line("Flags", REG_VALUE_TYPE(4), &1u32.to_le_bytes());
        assert_eq!(line, r#""Flags"=dword:00000001"#);
    }

    #[test]
    fn value_line_chaine_avec_controle_passe_en_hex() {
        // Un \r\n dans la donnée casserait la ligne du .reg : hex(1) le préserve.
        let line = value_line("L", REG_VALUE_TYPE(1), &utf16le("a\r\nb"));
        assert!(line.starts_with(r#""L"=hex(1):"#), "{line}");
    }

    #[test]
    fn value_line_binaire_et_expand_gardent_le_type() {
        assert_eq!(value_line("B", REG_VALUE_TYPE(3), &[0xDE, 0xAD]), r#""B"=hex:de,ad"#);
        // REG_EXPAND_SZ (2) doit conserver son type via hex(2): pour un import fidèle.
        let expand = value_line("E", REG_VALUE_TYPE(2), &utf16le("%TEMP%"));
        assert!(expand.starts_with(r#""E"=hex(2):"#), "{expand}");
    }

    #[test]
    fn reg_complet_a_entete_et_cle() {
        let reg = value_reg(
            r"HKEY_CURRENT_USER\SOFTWARE\Test",
            "V",
            REG_VALUE_TYPE(1),
            &utf16le("x"),
        );
        assert!(reg.starts_with("Windows Registry Editor Version 5.00\r\n"));
        assert!(reg.contains("[HKEY_CURRENT_USER\\SOFTWARE\\Test]\r\n"));
        // BOM UTF-16LE en tête du fichier écrit.
        assert_eq!(&utf16le_with_bom(&reg)[..2], &[0xFF, 0xFE]);
    }
}
