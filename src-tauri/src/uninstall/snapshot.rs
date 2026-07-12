use std::collections::BTreeSet;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::UninstallRequest;
use crate::inventory::{is_msiexec, parse_command_exe, Origin, Scope};
use crate::shortcuts;

/// Tout ce que la clé Uninstall emporte avec elle (piège 11) : capturé avant
/// de lancer le désinstalleur, persisté, puis relu par le scan de la phase 3.
/// Ne contient que des faits bruts — aucune zone n'est parcourue ici.
#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct UninstallSnapshot {
    pub name: String,
    /// Nom réduit aux alphanumériques minuscules — le seul variant normalisé
    /// dont le snapshot a besoin ; la vraie normalisation reste phase 3.
    pub flat_name: String,
    pub publisher: Option<String>,
    pub version: Option<String>,
    pub origin: Origin,
    pub scope: Scope,
    pub install_dir: Option<String>,
    pub size_bytes: Option<u64>,
    pub installed_on: Option<String>,
    pub registry_key: Option<String>,
    pub product_code: Option<String>,
    pub package_full_name: Option<String>,
    pub executables: Vec<String>,
    pub shortcuts: Vec<ShortcutFact>,
    pub captured_at: String,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutFact {
    pub lnk: String,
    pub target: String,
}

pub fn capture(req: &UninstallRequest, captured_at: String) -> UninstallSnapshot {
    let shortcuts = req.install_dir.as_deref().map(shortcuts_in).unwrap_or_default();
    UninstallSnapshot {
        name: req.name.clone(),
        flat_name: flatten(&req.name),
        publisher: req.publisher.clone(),
        version: req.version.clone(),
        origin: req.origin,
        scope: req.scope,
        install_dir: req.install_dir.clone(),
        size_bytes: req.size_bytes,
        installed_on: req.installed_on.clone(),
        registry_key: req.registry_key.clone(),
        product_code: product_code(req),
        package_full_name: req.package_full_name.clone(),
        executables: executables(req),
        shortcuts,
        captured_at,
    }
}

/// Exécutables à la racine du dossier d'installation, plus celui revendiqué
/// par le désinstalleur. Énumération superficielle uniquement — la récursion
/// et les autres zones sont l'affaire du scanner (phase 3).
fn executables(req: &UninstallRequest) -> Vec<String> {
    let mut found = BTreeSet::new();
    if let Some(dir) = &req.install_dir {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let is_exe = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"));
                if is_exe && entry.file_type().is_ok_and(|t| t.is_file()) {
                    found.insert(path.to_string_lossy().to_string());
                }
            }
        }
    }
    let command = req.uninstall_string.as_deref().or(req.quiet_uninstall_string.as_deref());
    if let Some(exe) = command.and_then(parse_command_exe) {
        if !is_msiexec(&exe) && Path::new(&exe).is_file() {
            found.insert(exe);
        }
    }
    found.into_iter().collect()
}

/// Raccourcis (menu Démarrer, Bureau, SendTo) dont la cible tombe dans le
/// dossier d'installation : un bon désinstalleur les retire, les autres non —
/// le scan doit savoir lesquels existaient.
fn shortcuts_in(dir: &str) -> Vec<ShortcutFact> {
    let base = canon(dir);
    if base.is_empty() {
        return Vec::new();
    }
    let prefix = format!("{base}\\");
    shortcuts::all_shortcuts()
        .into_iter()
        .filter(|s| {
            let target = canon(&s.target);
            target == base || target.starts_with(&prefix)
        })
        .map(|s| ShortcutFact { lnk: s.lnk.to_string_lossy().to_string(), target: s.target })
        .collect()
}

fn product_code(req: &UninstallRequest) -> Option<String> {
    let from_key = req.registry_key.as_deref().and_then(|k| k.rsplit('\\').next());
    if let Some(guid) = from_key.filter(|s| looks_like_guid(s)) {
        return Some(guid.to_string());
    }
    let command = req.uninstall_string.as_deref()?;
    let start = command.find('{')?;
    let candidate = &command[start..command.len().min(start + 38)];
    looks_like_guid(candidate).then(|| candidate.to_string())
}

fn looks_like_guid(s: &str) -> bool {
    s.len() == 38
        && s.starts_with('{')
        && s.ends_with('}')
        && s.bytes().filter(|&b| b == b'-').count() == 4
}

fn flatten(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase()
}

fn canon(path: &str) -> String {
    path.trim().to_lowercase().replace('/', "\\").trim_end_matches('\\').to_string()
}
