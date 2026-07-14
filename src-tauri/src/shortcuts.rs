use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use windows::core::{Interface, GUID, PCWSTR};
use windows::Win32::Storage::FileSystem::WIN32_FIND_DATAW;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile,
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READ,
};
use windows::Win32::UI::Shell::{
    IShellLinkW, SHGetKnownFolderPath, ShellLink, FOLDERID_Desktop, FOLDERID_PublicDesktop,
    KNOWN_FOLDER_FLAG,
};

pub struct Shortcut {
    pub lnk: PathBuf,
    pub target: String,
}

/// Les .lnk du menu Démarrer (utilisateur + commun) avec leur cible résolue —
/// index de résolution du dossier d'installation à l'inventaire.
pub fn start_menu_shortcuts() -> Vec<Shortcut> {
    collect(&start_menu_roots())
}

/// Menu Démarrer, Bureau (utilisateur + public) et SendTo : toutes les zones
/// de raccourcis que l'instantané et le scan couvrent.
pub fn all_shortcuts() -> Vec<Shortcut> {
    collect(&shortcut_roots())
}

/// Les racines de raccourcis elles-mêmes — jamais des cibles de retrait, la
/// garde du scan s'en sert pour les interdire et y arrêter la passe des
/// parents vides.
pub fn shortcut_roots() -> Vec<PathBuf> {
    let mut roots = start_menu_roots();
    // Le Bureau réel passe par le dossier connu : OneDrive (Known Folder Move)
    // le déplace hors de %USERPROFILE%\Desktop sur beaucoup de machines.
    let user_desktop = known_folder(&FOLDERID_Desktop)
        .or_else(|| std::env::var("USERPROFILE").ok().map(|p| Path::new(&p).join("Desktop")));
    let public_desktop = known_folder(&FOLDERID_PublicDesktop)
        .or_else(|| std::env::var("PUBLIC").ok().map(|p| Path::new(&p).join("Desktop")));
    roots.extend(user_desktop);
    roots.extend(public_desktop);
    if let Ok(appdata) = std::env::var("APPDATA") {
        roots.push(Path::new(&appdata).join(r"Microsoft\Windows\SendTo"));
    }
    roots
}

pub fn start_menu_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for base in ["APPDATA", "ProgramData"] {
        if let Ok(root) = std::env::var(base) {
            roots.push(Path::new(&root).join(r"Microsoft\Windows\Start Menu\Programs"));
        }
    }
    roots
}

/// Les racines de zone communes au résolveur d'inventaire et à la garde du scan :
/// jamais des cibles de retrait, seulement des repères qu'aucun des deux ne
/// propose entiers. La liste des dossiers vit ici une seule fois ; chaque appelant
/// les canonise avec sa propre fonction et y ajoute ses extras (Bureau, %TEMP%,
/// racines de raccourcis).
pub fn user_zone_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for var in [
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramData",
        "APPDATA",
        "LOCALAPPDATA",
        "USERPROFILE",
        "PUBLIC",
    ] {
        if let Ok(v) = std::env::var(var) {
            roots.push(PathBuf::from(v));
        }
    }
    if let Ok(appdata) = std::env::var("APPDATA") {
        if let Some(parent) = Path::new(&appdata).parent() {
            roots.push(parent.join("LocalLow"));
        }
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        roots.push(Path::new(&local).join("Programs"));
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        for shell in ["Documents", "Downloads"] {
            roots.push(Path::new(&profile).join(shell));
        }
    }
    roots
}

fn known_folder(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let path = SHGetKnownFolderPath(id, KNOWN_FOLDER_FLAG(0), None).ok()?;
        let value = path.to_string().ok();
        CoTaskMemFree(Some(path.0 as *const _));
        value.filter(|s| !s.is_empty()).map(PathBuf::from)
    }
}

/// Résout les cibles de tous les .lnk sous les racines données. Ne suit jamais
/// les liens symboliques pendant le parcours.
fn collect(roots: &[PathBuf]) -> Vec<Shortcut> {
    let mut lnk_files = Vec::new();
    for dir in roots {
        walk(dir, 0, &mut lnk_files);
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
