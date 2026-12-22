//! Lecture du bloc VS_VERSIONINFO d'un exécutable : de quoi identifier un
//! programme qu'aucune clé Uninstall ne décrit — un orphelin dont le
//! désinstalleur a disparu, un portable installé à la main. Nom du produit et
//! éditeur amorcent alors le scan du retrait forcé (phase 7).

use std::ffi::c_void;

use windows::core::{w, PCWSTR};
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};

#[derive(Default)]
pub struct VersionInfo {
    pub product_name: Option<String>,
    pub company_name: Option<String>,
    pub file_description: Option<String>,
}

impl VersionInfo {
    fn is_empty(&self) -> bool {
        self.product_name.is_none() && self.company_name.is_none() && self.file_description.is_none()
    }
}

pub fn read(path: &str) -> Option<VersionInfo> {
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    let file = PCWSTR(wide.as_ptr());

    let size = unsafe { GetFileVersionInfoSizeW(file, None) };
    if size == 0 {
        return None;
    }
    let mut block = vec![0u8; size as usize];
    unsafe { GetFileVersionInfoW(file, None, size, block.as_mut_ptr() as *mut c_void) }.ok()?;

    let langs = translations(&block);
    let info = VersionInfo {
        product_name: query_first(&block, &langs, "ProductName"),
        company_name: query_first(&block, &langs, "CompanyName"),
        file_description: query_first(&block, &langs, "FileDescription"),
    };
    (!info.is_empty()).then_some(info)
}

/// Les couples (langID, codepage) que le fichier déclare, suivis des replis les
/// plus courants — un binaire ne renseigne pas toujours sa table de traduction.
fn translations(block: &[u8]) -> Vec<(u16, u16)> {
    let mut langs = Vec::new();
    let mut ptr: *mut c_void = std::ptr::null_mut();
    let mut len = 0u32;
    let ok = unsafe {
        VerQueryValueW(
            block.as_ptr() as *const c_void,
            w!("\\VarFileInfo\\Translation"),
            &mut ptr,
            &mut len,
        )
    };
    if ok.as_bool() && !ptr.is_null() {
        let table = unsafe { std::slice::from_raw_parts(ptr as *const u16, len as usize / 2) };
        for pair in table.as_chunks::<2>().0 {
            langs.push((pair[0], pair[1]));
        }
    }
    for fallback in [(0x0409, 0x04b0), (0x0409, 0x04e4), (0x0000, 0x04b0), (0x0409, 0x0000)] {
        if !langs.contains(&fallback) {
            langs.push(fallback);
        }
    }
    langs
}

fn query_first(block: &[u8], langs: &[(u16, u16)], field: &str) -> Option<String> {
    langs.iter().find_map(|(lang, cp)| query(block, *lang, *cp, field))
}

fn query(block: &[u8], lang: u16, cp: u16, field: &str) -> Option<String> {
    let sub = format!("\\StringFileInfo\\{lang:04x}{cp:04x}\\{field}");
    let wide: Vec<u16> = sub.encode_utf16().chain(std::iter::once(0)).collect();
    let mut ptr: *mut c_void = std::ptr::null_mut();
    let mut len = 0u32;
    let ok = unsafe {
        VerQueryValueW(block.as_ptr() as *const c_void, PCWSTR(wide.as_ptr()), &mut ptr, &mut len)
    };
    if !ok.as_bool() || ptr.is_null() || len == 0 {
        return None;
    }
    let text = unsafe { std::slice::from_raw_parts(ptr as *const u16, len as usize) };
    let value = String::from_utf16_lossy(text);
    let trimmed = value.trim_matches(['\0', ' ', '\t']).to_string();
    (!trimmed.is_empty()).then_some(trimmed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Un exécutable système porte toujours son bloc de version : le lecteur doit
    /// en retirer l'éditeur Microsoft. (Lecture seule — jamais un candidat au
    /// retrait : C:\Windows n'est pas une zone de scan.)
    #[test]
    fn lit_editeur_d_un_binaire_systeme() {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let notepad = format!(r"{root}\System32\notepad.exe");
        if !std::path::Path::new(&notepad).is_file() {
            println!("notepad.exe absent — test ignoré");
            return;
        }
        let info = read(&notepad).expect("notepad porte un bloc de version");
        let company = info.company_name.unwrap_or_default();
        assert!(company.contains("Microsoft"), "éditeur lu : {company:?}");
    }

    #[test]
    fn fichier_sans_bloc_de_version_rend_none() {
        let dir = std::env::temp_dir().join(format!("exerese-ver-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("vide.exe");
        std::fs::write(&file, b"pas un vrai exe").unwrap();
        assert!(read(&file.to_string_lossy()).is_none());
        std::fs::remove_dir_all(&dir).ok();
    }
}
