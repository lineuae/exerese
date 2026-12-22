use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegEnumValueW, RegOpenKeyExW, RegQueryValueExW, HKEY, KEY_READ,
    KEY_WOW64_32KEY, KEY_WOW64_64KEY, REG_EXPAND_SZ, REG_SAM_FLAGS, REG_SZ, REG_VALUE_TYPE,
};

pub use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum View {
    Default,
    Force64,
    Force32,
}

/// La ruche visée, dite indépendamment du handle Win32 : le joint d'environnement
/// du scan (`scan/env.rs`) s'exprime en `Hive`, et `hkey()` retombe sur le handle
/// réel côté production. Un fixture de test, lui, n'a besoin que de la ruche.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Hive {
    LocalMachine,
    CurrentUser,
}

impl Hive {
    pub fn hkey(self) -> HKEY {
        match self {
            Hive::LocalMachine => HKEY_LOCAL_MACHINE,
            Hive::CurrentUser => HKEY_CURRENT_USER,
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Découpe un chemin d'affichage `HKEY_…\sous\clé` en sa ruche et son
/// sous-chemin. Les résidus, l'instantané et le scan produisent tous cette forme
/// (WOW6432Node explicite), donc ouvrir en vue 64 bits retombe sur la clé
/// physique exacte quelle que soit l'origine.
pub fn split_display(display: &str) -> Option<(HKEY, &str)> {
    let (root, sub) = display.split_once('\\')?;
    let root = match root {
        "HKEY_LOCAL_MACHINE" => HKEY_LOCAL_MACHINE,
        "HKEY_CURRENT_USER" => HKEY_CURRENT_USER,
        _ => return None,
    };
    Some((root, sub))
}

pub fn expand_env(s: &str) -> String {
    if !s.contains('%') {
        return s.to_string();
    }
    let src = wide(s);
    let mut buf = vec![0u16; 1024];
    let mut n = unsafe { ExpandEnvironmentStringsW(PCWSTR(src.as_ptr()), Some(&mut buf)) };
    if n as usize > buf.len() {
        // Trop long pour le tampon : n porte la taille requise, on retente.
        buf = vec![0u16; n as usize];
        n = unsafe { ExpandEnvironmentStringsW(PCWSTR(src.as_ptr()), Some(&mut buf)) };
    }
    if n == 0 || n as usize > buf.len() {
        return s.to_string();
    }
    String::from_utf16_lossy(&buf[..n as usize - 1])
}

pub struct Key {
    handle: HKEY,
    sam: REG_SAM_FLAGS,
}

impl Key {
    pub fn open(root: HKEY, path: &str, view: View) -> Option<Key> {
        let sam = REG_SAM_FLAGS(
            KEY_READ.0
                | match view {
                    View::Default => 0,
                    View::Force64 => KEY_WOW64_64KEY.0,
                    View::Force32 => KEY_WOW64_32KEY.0,
                },
        );
        let path = wide(path);
        let mut handle = HKEY::default();
        let status =
            unsafe { RegOpenKeyExW(root, PCWSTR(path.as_ptr()), Some(0), sam, &mut handle) };
        (status == ERROR_SUCCESS).then_some(Key { handle, sam })
    }

    pub fn open_sub(&self, name: &str) -> Option<Key> {
        let path = wide(name);
        let mut handle = HKEY::default();
        let status = unsafe {
            RegOpenKeyExW(self.handle, PCWSTR(path.as_ptr()), Some(0), self.sam, &mut handle)
        };
        (status == ERROR_SUCCESS).then_some(Key { handle, sam: self.sam })
    }

    pub fn subkey_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        let mut index = 0u32;
        loop {
            let mut buf = vec![0u16; 512];
            let mut len = buf.len() as u32;
            let status = unsafe {
                RegEnumKeyExW(
                    self.handle,
                    index,
                    Some(windows::core::PWSTR(buf.as_mut_ptr())),
                    &mut len,
                    None,
                    None,
                    None,
                    None,
                )
            };
            if status == ERROR_NO_MORE_ITEMS {
                break;
            }
            if status == ERROR_SUCCESS {
                names.push(String::from_utf16_lossy(&buf[..len as usize]));
            } else if status != ERROR_MORE_DATA {
                break;
            }
            index += 1;
        }
        names
    }

    pub fn value_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        let mut index = 0u32;
        loop {
            let mut buf = vec![0u16; 1024];
            let mut len = buf.len() as u32;
            let status = unsafe {
                RegEnumValueW(
                    self.handle,
                    index,
                    Some(windows::core::PWSTR(buf.as_mut_ptr())),
                    &mut len,
                    None,
                    None,
                    None,
                    None,
                )
            };
            if status == ERROR_NO_MORE_ITEMS {
                break;
            }
            if status == ERROR_SUCCESS {
                names.push(String::from_utf16_lossy(&buf[..len as usize]));
            } else if status != ERROR_MORE_DATA {
                break;
            }
            index += 1;
        }
        names
    }

    /// Type et octets bruts d'une valeur, tels quels — la sauvegarde .reg d'une
    /// valeur isolée (phase 5) en a besoin pour la resérialiser fidèlement.
    pub fn raw_value(&self, name: &str) -> Option<(REG_VALUE_TYPE, Vec<u8>)> {
        let name = wide(name);
        let mut kind = REG_VALUE_TYPE::default();
        let mut size = 0u32;
        let status = unsafe {
            RegQueryValueExW(
                self.handle,
                PCWSTR(name.as_ptr()),
                None,
                Some(&mut kind),
                None,
                Some(&mut size),
            )
        };
        if status != ERROR_SUCCESS {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        let mut size2 = size;
        let status = unsafe {
            RegQueryValueExW(
                self.handle,
                PCWSTR(name.as_ptr()),
                None,
                Some(&mut kind),
                Some(data.as_mut_ptr()),
                Some(&mut size2),
            )
        };
        (status == ERROR_SUCCESS).then(|| {
            data.truncate(size2 as usize);
            (kind, data)
        })
    }

    pub fn string(&self, name: &str) -> Option<String> {
        let (kind, data) = self.raw_value(name)?;
        if kind != REG_SZ && kind != REG_EXPAND_SZ {
            return None;
        }
        let units: Vec<u16> = data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_le_bytes(c))
            .take_while(|&u| u != 0)
            .collect();
        let value = String::from_utf16_lossy(&units);
        let value = if kind == REG_EXPAND_SZ { expand_env(&value) } else { value };
        let value = value.trim().to_string();
        (!value.is_empty()).then_some(value)
    }

    pub fn dword(&self, name: &str) -> Option<u32> {
        let (kind, data) = self.raw_value(name)?;
        (kind.0 == 4 && data.len() >= 4)
            .then(|| u32::from_le_bytes([data[0], data[1], data[2], data[3]]))
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.handle);
        }
    }
}
