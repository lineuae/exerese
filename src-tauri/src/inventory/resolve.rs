use std::path::Path;

use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Storage::FileSystem::GetLongPathNameW;
use windows::Win32::System::ApplicationInstallationAndServicing::MsiGetProductInfoW;

use super::{IconSource, LocationSource, Origin, Program};
use crate::registry::{expand_env, Key, View, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use crate::shortcuts;

/// Radicaux d'exécutables trop génériques pour identifier un programme.
const GENERIC_STEMS: &[&str] = &[
    "setup", "install", "installer", "uninstall", "uninst", "update", "updater", "launcher",
    "helper", "app", "run",
];

pub struct Resolver {
    app_paths: Vec<(String, String)>,
    shortcuts: Option<Vec<(String, String)>>,
    windir: String,
    temp: String,
    zone_roots: Vec<String>,
}

impl Resolver {
    pub fn new() -> Resolver {
        let mut zone_roots: Vec<String> =
            shortcuts::user_zone_roots().iter().map(|p| canon(&p.to_string_lossy())).collect();
        // Le Bureau sous sa forme classique suffit ici ; la garde du scan, elle,
        // le résout aussi via le dossier connu (OneDrive) — inutile au résolveur.
        if let Ok(v) = std::env::var("USERPROFILE") {
            zone_roots.push(format!(r"{}\desktop", canon(&v)));
        }
        Resolver {
            app_paths: app_paths_index(),
            shortcuts: None,
            windir: std::env::var("SystemRoot").map(|v| canon(&v)).unwrap_or_default(),
            temp: std::env::var("TEMP").map(|v| canon(&v)).unwrap_or_default(),
            zone_roots,
        }
    }

    pub fn resolve(&mut self, program: &mut Program) {
        program.orphan = is_orphan(program);

        if let Some(raw) = program.install_dir.take() {
            if let Some(dir) = self.validate_dir(&raw) {
                self.found(program, dir, LocationSource::InstallLocation);
                return;
            }
        }

        if let Some(IconSource::File { path, .. }) = &program.icon {
            if Path::new(path).is_file() {
                if let Some(dir) = parent_of(path).and_then(|d| self.validate_dir(&d)) {
                    self.found(program, dir, LocationSource::DisplayIcon);
                    return;
                }
            }
        }

        let command = program
            .quiet_uninstall_string
            .as_deref()
            .or(program.uninstall_string.as_deref());
        if let Some(exe) = command.and_then(parse_command_exe) {
            if !is_msiexec(&exe) && Path::new(&exe).is_file() {
                if let Some(dir) = parent_of(&exe).and_then(|d| self.validate_dir(&d)) {
                    self.found(program, dir, LocationSource::UninstallString);
                    return;
                }
            }
        }

        if program.origin == Origin::Msi {
            if let Some(dir) = msi_install_location(program).and_then(|d| self.validate_dir(&d)) {
                self.found(program, dir, LocationSource::MsiDatabase);
                return;
            }
        }

        if let Some(dir) = self.match_app_paths(&program.name) {
            self.found(program, dir, LocationSource::AppPaths);
            return;
        }

        if let Some(dir) = self.match_shortcuts(&program.name) {
            self.found(program, dir, LocationSource::Shortcut);
        }
    }

    fn found(&self, program: &mut Program, dir: String, source: LocationSource) {
        program.install_dir = Some(dir);
        program.install_dir_source = Some(source);
    }

    /// Un dossier n'est retenu que s'il existe, hors Windows et hors %TEMP%,
    /// et qu'il n'est pas lui-même la racine d'une zone (Program Files nu…).
    fn validate_dir(&self, raw: &str) -> Option<String> {
        let cleaned = expand_env(raw.trim().trim_matches('"'));
        let cleaned = cleaned.trim_end_matches(['\\', '/']).to_string();
        if cleaned.len() < 4 || cleaned.as_bytes().get(1) != Some(&b':') {
            return None;
        }
        if !Path::new(&cleaned).is_dir() {
            return None;
        }
        let cleaned = long_path(&cleaned).unwrap_or(cleaned);
        let low = canon(&cleaned);
        if self.zone_roots.iter().any(|root| *root == low) {
            return None;
        }
        for forbidden in [&self.windir, &self.temp] {
            if !forbidden.is_empty()
                && (low == *forbidden || low.starts_with(&format!(r"{forbidden}\")))
            {
                return None;
            }
        }
        Some(cleaned)
    }

    fn match_app_paths(&self, name: &str) -> Option<String> {
        let tokens = tokens(name);
        let flat = flatten(name);
        for (stem, dir) in &self.app_paths {
            let stem = stem.trim_end_matches(|c: char| c.is_ascii_digit());
            if stem.len() < 3 || GENERIC_STEMS.contains(&stem) {
                continue;
            }
            let hit = tokens.iter().any(|t| t == stem) || (stem.len() >= 5 && flat.contains(stem));
            if hit {
                if let Some(dir) = self.validate_dir(dir) {
                    return Some(dir);
                }
            }
        }
        None
    }

    fn match_shortcuts(&mut self, name: &str) -> Option<String> {
        let index = self.shortcuts.get_or_insert_with(|| {
            shortcuts::start_menu_shortcuts()
                .into_iter()
                .filter(|s| Path::new(&s.target).is_file())
                .filter_map(|s| {
                    let stem = s.lnk.file_stem()?.to_string_lossy().to_string();
                    Some((flatten(&stem), s.target))
                })
                .collect()
        });
        let flat = flatten(name);
        let exact = index.iter().find(|(stem, _)| *stem == flat);
        let loose = index.iter().find(|(stem, _)| {
            stem.len() >= 5 && flat.len() >= 5 && (stem.contains(&flat) || flat.contains(stem))
        });
        let (_, target) = exact.or(loose)?;
        let dir = parent_of(target)?;
        self.validate_dir(&dir)
    }
}

fn app_paths_index() -> Vec<(String, String)> {
    const APP_PATHS: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths";
    let roots = [
        (HKEY_LOCAL_MACHINE, View::Force64),
        (HKEY_LOCAL_MACHINE, View::Force32),
        (HKEY_CURRENT_USER, View::Default),
    ];
    let mut index = Vec::new();
    for (root, view) in roots {
        let Some(key) = Key::open(root, APP_PATHS, view) else {
            continue;
        };
        for name in key.subkey_names() {
            let Some(sub) = key.open_sub(&name) else {
                continue;
            };
            let dir = sub
                .string("Path")
                .map(|p| p.trim_end_matches([';', '\\']).to_string())
                .or_else(|| sub.string("").and_then(|exe| parent_of(&exe)));
            if let Some(dir) = dir {
                let stem = name.to_lowercase();
                let stem = stem.strip_suffix(".exe").unwrap_or(&stem).to_string();
                index.push((stem, dir));
            }
        }
    }
    index
}

/// La base de l'installeur Windows connaît souvent le dossier que la clé
/// Uninstall ne déclare pas.
fn msi_install_location(program: &Program) -> Option<String> {
    let product = product_code(program)?;
    let wide: Vec<u16> = product.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let status = MsiGetProductInfoW(
            PCWSTR(wide.as_ptr()),
            w!("InstallLocation"),
            Some(PWSTR(buf.as_mut_ptr())),
            Some(&mut len),
        );
        if status != 0 || len == 0 {
            return None;
        }
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }
}

fn product_code(program: &Program) -> Option<String> {
    let from_key = program
        .registry_key
        .as_deref()
        .and_then(|k| k.rsplit('\\').next())
        .filter(|s| looks_like_guid(s));
    if let Some(guid) = from_key {
        return Some(guid.to_string());
    }
    let command = program.uninstall_string.as_deref()?;
    let start = command.find('{')?;
    let candidate = &command[start..command.len().min(start + 38)];
    looks_like_guid(candidate).then(|| candidate.to_string())
}

fn looks_like_guid(s: &str) -> bool {
    s.len() == 38 && s.starts_with('{') && s.ends_with('}') && s.bytes().filter(|&b| b == b'-').count() == 4
}

fn is_orphan(program: &Program) -> bool {
    let command = program
        .quiet_uninstall_string
        .as_deref()
        .or(program.uninstall_string.as_deref());
    let Some(command) = command else {
        return true;
    };
    let Some(exe) = parse_command_exe(command) else {
        return true;
    };
    // Commande nue sans chemin (rundll32…) : résolue via PATH, injugeable.
    if !exe.contains('\\') || is_msiexec(&exe) {
        return false;
    }
    !Path::new(&exe).is_file()
}

/// Extrait le chemin d'exécutable revendiqué par une ligne de commande,
/// qu'il existe encore ou non. Un chemin court 8.3 encore présent sur disque
/// est redéployé en chemin long : les comparaisons canoniques du scan ne
/// voient jamais `PROGRA~1`.
pub fn parse_command_exe(command: &str) -> Option<String> {
    let exe = parse_command_exe_raw(command)?;
    Some(long_path(&exe).unwrap_or(exe))
}

fn parse_command_exe_raw(command: &str) -> Option<String> {
    let command = expand_env(command.trim());
    if command.is_empty() {
        return None;
    }
    if let Some(rest) = command.strip_prefix('"') {
        let exe = rest.split('"').next()?.trim();
        return (!exe.is_empty()).then(|| exe.to_string());
    }
    if Path::new(&command).is_file() {
        return Some(command);
    }
    // Chemin non cité avec espaces : le plus long préfixe existant gagne.
    let mut best = None;
    for (i, _) in command.match_indices(' ') {
        if Path::new(&command[..i]).is_file() {
            best = Some(command[..i].to_string());
        }
    }
    if best.is_some() {
        return best;
    }
    for marker in [" /", " -"] {
        if let Some(i) = command.find(marker) {
            let exe = command[..i].trim();
            return (!exe.is_empty()).then(|| exe.to_string());
        }
    }
    command.split(' ').next().map(str::to_string)
}

pub fn is_msiexec(exe: &str) -> bool {
    Path::new(exe)
        .file_stem()
        .is_some_and(|s| s.eq_ignore_ascii_case("msiexec"))
}

/// La forme longue d'un chemin court 8.3 (`C:\PROGRA~1\…`), si la cible existe
/// encore. Les UninstallString et ImagePath d'installeurs anciens en portent ;
/// non redéployés, ils échappent à toute comparaison canonique.
fn long_path(path: &str) -> Option<String> {
    if !path.contains('~') {
        return None;
    }
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    let mut buf = vec![0u16; 512];
    let mut n = unsafe { GetLongPathNameW(PCWSTR(wide.as_ptr()), Some(&mut buf)) };
    if n as usize > buf.len() {
        buf = vec![0u16; n as usize];
        n = unsafe { GetLongPathNameW(PCWSTR(wide.as_ptr()), Some(&mut buf)) };
    }
    (n > 0 && (n as usize) <= buf.len()).then(|| String::from_utf16_lossy(&buf[..n as usize]))
}

fn parent_of(path: &str) -> Option<String> {
    Path::new(path).parent().map(|p| p.to_string_lossy().to_string())
}

fn canon(path: &str) -> String {
    path.to_lowercase().replace('/', "\\").trim_end_matches('\\').to_string()
}

fn flatten(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase()
}

fn tokens(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect()
}
