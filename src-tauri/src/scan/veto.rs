//! Les vetos : le filet qui prime sur tout score. Un item vétoté n'est jamais
//! retirable, quelle que soit sa confiance (PROJECT.md § Modèle de sécurité).
//! Du moins cher au plus cher : cross-référence (logique), runtime (nom), puis
//! propriété système (Win32), réservée aux zones machine et n'entrant en jeu
//! que sur un candidat déjà au-dessus du plancher.
//!
//! Le veto « signé Microsoft » de la spec reposait sur WinVerifyTrust +
//! WTHelperGetProvSignerFromChain pour lire le signataire ; ces helpers ne sont
//! pas exposés par windows 0.61, et une signature *valide* seule ne peut pas
//! vétôter (elle protégerait les résidus de toute app tierce signée). Il est
//! donc reporté (voir TODO.md). Les composants système restent couverts par la
//! propriété TrustedInstaller, la liste des runtimes et la cross-référence.

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{LocalFree, ERROR_SUCCESS, HLOCAL};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, GetNamedSecurityInfoW, SE_FILE_OBJECT,
};
use windows::Win32::Security::{OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID};

use super::score::canon;
use super::{name, ResidueKind, ScanSeed};
use crate::inventory::Inventory;

const TRUSTED_INSTALLER_SID: &str =
    "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";

/// Composants partagés que rien ne doit retirer au nom d'une autre app : les
/// désinstaller casse le reste de la machine. Reconnus au nom.
const RUNTIME_MARKERS: &[&str] = &[
    "visual c++", "vc++ redist", "vcredist", "vc_redist", "vcruntime", "webview2",
    "directx", ".net framework", ".net runtime", ".net core", "dotnet",
    "microsoft edge webview", "windows sdk", "java(tm)", "java runtime", "jre",
    "openjdk", "redistributable", "microsoft edge update",
];

pub struct Guard {
    /// (dossier canonique, nom) des AUTRES programmes installés : un chemin qui
    /// y tombe leur appartient.
    other_dirs: Vec<(String, String)>,
    other_names: Vec<(String, String)>,
    seed_is_runtime: bool,
    machine_zones: Vec<String>,
    /// Racines qu'on ne propose jamais entières : C:\Windows, une racine de
    /// lecteur nue, la racine nue d'une zone (Program Files sans app). Défense
    /// en profondeur si un seed malformé arrivait avec un tel dossier.
    windir: String,
    zone_roots: Vec<String>,
}

impl Guard {
    pub fn new(seed: &ScanSeed, inventory: &Inventory) -> Guard {
        let seed_dir = seed.install_dir.as_deref().map(canon).filter(|d| !d.is_empty());
        let mut other_dirs = Vec::new();
        let mut other_names = Vec::new();
        for p in &inventory.programs {
            let same_key = p.registry_key.is_some() && p.registry_key == seed.registry_key;
            let same_dir = seed_dir.is_some() && p.install_dir.as_deref().map(canon) == seed_dir;
            let same_id = p.name == seed.name && p.publisher == seed.publisher;
            if same_key || same_dir || same_id {
                continue;
            }
            if let Some(dir) = &p.install_dir {
                let dir = canon(dir);
                if !dir.is_empty() {
                    other_dirs.push((dir, p.name.clone()));
                }
            }
            let flat = name::normalize(&p.name).flat;
            if !flat.is_empty() {
                other_names.push((flat, p.name.clone()));
            }
        }

        let env_canon = |v: &str| std::env::var(v).ok().map(|s| canon(&s)).filter(|s| !s.is_empty());
        let machine_zones: Vec<String> =
            ["ProgramFiles", "ProgramFiles(x86)", "ProgramData"].iter().filter_map(|v| env_canon(v)).collect();

        let mut zone_roots: Vec<String> = ["ProgramFiles", "ProgramFiles(x86)", "ProgramData", "APPDATA", "LOCALAPPDATA", "USERPROFILE", "TEMP"]
            .iter()
            .filter_map(|v| env_canon(v))
            .collect();
        if let Some(appdata) = env_canon("APPDATA") {
            if let Some(parent) = std::path::Path::new(&appdata).parent() {
                zone_roots.push(canon(&parent.join("LocalLow").to_string_lossy()));
            }
        }
        if let Some(profile) = env_canon("USERPROFILE") {
            zone_roots.push(format!(r"{profile}\documents"));
        }

        Guard {
            other_dirs,
            other_names,
            seed_is_runtime: is_runtime(&seed.name),
            machine_zones,
            windir: env_canon("SystemRoot").unwrap_or_default(),
            zone_roots,
        }
    }

    /// Emplacement qu'on n'ajoute jamais, quel que soit le score : sous
    /// C:\Windows, une racine de lecteur nue, ou la racine nue d'une zone.
    /// Écarté en silence (jamais montré, pas même « protégé »).
    pub fn forbidden(&self, kind: ResidueKind, path: &str) -> bool {
        // Seuls les chemins de fichiers ont des zones interdites ; une clé de
        // registre ou un objet système (dont le « chemin » est un nom de service)
        // ne s'y mesure pas.
        if !matches!(kind, ResidueKind::Folder | ResidueKind::File | ResidueKind::Shortcut) {
            return false;
        }
        let low = canon(path);
        if low.len() <= 3 {
            return true;
        }
        if !self.windir.is_empty() && under(&low, &self.windir) {
            return true;
        }
        self.zone_roots.contains(&low)
    }

    /// Un autre programme installé porte exactement ce nom : le résidu pourrait
    /// être le sien. Pénalité, jamais veto — l'utilisateur tranche.
    pub fn rival(&self, match_text: &str) -> Option<String> {
        let flat = name::normalize(match_text).flat;
        if flat.chars().count() < 5 {
            return None;
        }
        self.other_names.iter().find(|(f, _)| *f == flat).map(|(_, raw)| raw.clone())
    }

    pub fn veto(&self, kind: ResidueKind, path: &str, label: &str) -> Option<String> {
        if !matches!(kind, ResidueKind::Folder | ResidueKind::File | ResidueKind::Shortcut) {
            return None;
        }
        let low = canon(path);

        if let Some((_, owner)) = self.other_dirs.iter().find(|(dir, _)| under(&low, dir)) {
            return Some(format!("Appartient à un autre programme installé, « {owner} »."));
        }

        if !self.seed_is_runtime && is_runtime(label) {
            return Some("Runtime partagé de Windows, laissé en place.".to_string());
        }

        if self.machine_zones.iter().any(|z| under(&low, z)) && is_trusted_installer(path) {
            return Some("Protégé par Windows (propriété TrustedInstaller).".to_string());
        }
        None
    }
}

/// `low` est le chemin `base` lui-même ou situé dessous.
fn under(low: &str, base: &str) -> bool {
    low == base || low.starts_with(&format!("{base}\\"))
}

fn is_runtime(name: &str) -> bool {
    let low = name.to_lowercase();
    RUNTIME_MARKERS.iter().any(|m| low.contains(m))
}

/// Propriétaire TrustedInstaller = fichier de composant Windows : intouchable,
/// même dans une zone blanche.
fn is_trusted_installer(path: &str) -> bool {
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    let mut sid = PSID::default();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    let status = unsafe {
        GetNamedSecurityInfoW(
            PCWSTR(wide.as_ptr()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&mut sid),
            None,
            None,
            None,
            &mut descriptor,
        )
    };
    if status != ERROR_SUCCESS {
        return false;
    }
    let matched = sid_string(sid).as_deref() == Some(TRUSTED_INSTALLER_SID);
    unsafe {
        let _ = LocalFree(Some(HLOCAL(descriptor.0)));
    }
    matched
}

fn sid_string(sid: PSID) -> Option<String> {
    let mut out = PWSTR::null();
    if unsafe { ConvertSidToStringSidW(sid, &mut out) }.is_err() || out.is_null() {
        return None;
    }
    let value = unsafe { out.to_string() }.ok();
    unsafe {
        let _ = LocalFree(Some(HLOCAL(out.0 as *mut _)));
    }
    value
}
