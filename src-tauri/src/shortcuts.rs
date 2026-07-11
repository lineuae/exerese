use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use windows::core::{Interface, PCWSTR};
use windows::Win32::Storage::FileSystem::WIN32_FIND_DATAW;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, STGM_READ,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

pub struct Shortcut {
    pub lnk: PathBuf,
    pub target: String,
}

/// Tous les .lnk du menu Démarrer (utilisateur + commun) avec leur cible
/// résolue. Ne suit jamais les liens symboliques pendant le parcours.
pub fn start_menu_shortcuts() -> Vec<Shortcut> {
    let mut lnk_files = Vec::new();
    for base in ["APPDATA", "ProgramData"] {
        if let Ok(root) = std::env::var(base) {
            let dir = Path::new(&root).join(r"Microsoft\Windows\Start Menu\Programs");
            walk(&dir, 0, &mut lnk_files);
        }
    }

    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let shortcuts = lnk_files
        .into_iter()
        .filter_map(|lnk| {
            let target = read_target(&lnk)?;
            Some(Shortcut { lnk, target })
        })
        .collect();
    if com.is_ok() {
        unsafe { CoUninitialize() };
    }
    shortcuts
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 6 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_symlink() {
            continue;
        }
        let path = entry.path();
        if kind.is_dir() {
            walk(&path, depth + 1, out);
        } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk")) {
            out.push(path);
        }
    }
}

fn read_target(lnk: &Path) -> Option<String> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let persist: IPersistFile = link.cast().ok()?;
        let wide: Vec<u16> = lnk.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        persist.Load(PCWSTR(wide.as_ptr()), STGM_READ).ok()?;

        let mut buf = [0u16; 1024];
        let mut find_data = WIN32_FIND_DATAW::default();
        link.GetPath(&mut buf, &mut find_data, 0).ok()?;
        let len = buf.iter().position(|&c| c == 0)?;
        if len == 0 {
            return None;
        }
        Some(crate::registry::expand_env(&String::from_utf16_lossy(&buf[..len])))
    }
}
