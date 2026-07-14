//! Le retrait forcé (phase 7) : amorcer un scan pour un programme qu'aucune clé
//! Uninstall n'aide plus à retirer — un orphelin dont le désinstalleur a
//! disparu, ou un portable posé à la main. L'identité vient du VS_VERSIONINFO de
//! l'exécutable (nom du produit, éditeur), à défaut du nom du dossier.
//!
//! La sécurité prime, comme partout ailleurs (PROJECT.md § Modèle de sécurité).
//! Une cible forcée n'est jamais un dossier partagé (Téléchargements, Bureau, une
//! racine de zone…), ni le dossier d'un programme encore installé sainement —
//! pour celui-là, c'est sa désinstallation native qui doit agir, jamais nous.
//! Le scan et le pré-vol repassent ensuite leurs propres vetos : ceci est une
//! première barrière, pas la seule.

use std::path::Path;

use crate::inventory::Inventory;
use crate::scan::ScanSeed;
use crate::version_info::{self, VersionInfo};

pub fn seed_from_path(raw: &str, inventory: &Inventory) -> Result<ScanSeed, String> {
    let path = raw.trim();
    let meta = std::fs::symlink_metadata(path).map_err(|_| "Ce chemin n'existe plus.".to_string())?;
    if meta.is_dir() {
        seed_from_dir(path, inventory)
    } else {
        seed_from_file(path, inventory)
    }
}

/// Un dossier choisi explicitement : c'est la cible, sous réserve des barrières.
fn seed_from_dir(dir: &str, inventory: &Inventory) -> Result<ScanSeed, String> {
    reject_shared_or_installed(dir, inventory)?;
    let info = first_root_exe(dir).as_deref().and_then(version_info::read).unwrap_or_default();
    Ok(build_seed(dir, info))
}

/// Un exécutable pointé : on remonte à son dossier, mais seulement s'il porte le
/// nom du programme — sinon le dossier est un fourre-tout ou un emplacement
/// partagé dont on ne proposera jamais la suppression entière.
fn seed_from_file(file: &str, inventory: &Inventory) -> Result<ScanSeed, String> {
    let parent = Path::new(file)
        .parent()
        .map(|d| d.to_string_lossy().to_string())
        .filter(|d| !d.is_empty())
        .ok_or("Ce fichier n'a pas de dossier parent identifiable.")?;

    let info = version_info::read(file).unwrap_or_default();
    let identity = info
        .product_name
        .clone()
        .or_else(|| stem(file))
        .unwrap_or_default();
    if !folder_named_after(&parent, &identity) {
        return Err("Ce fichier n'est pas dans un dossier à son nom. Pour retirer un programme portable, pointez son dossier ; pour effacer un fichier isolé, l'Explorateur suffit.".into());
    }

    reject_shared_or_installed(&parent, inventory)?;
    Ok(build_seed(&parent, info))
}

fn build_seed(dir: &str, info: VersionInfo) -> ScanSeed {
    let name = info
        .product_name
        .or(info.file_description)
        .map(|s| s.trim().to_string())
        .filter(|s| s.chars().count() >= 2)
        .unwrap_or_else(|| leaf(dir));
    let publisher = info.company_name.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    ScanSeed {
        name,
        publisher,
        install_dir: Some(dir.to_string()),
        registry_key: None,
        executables: root_exes(dir),
        captured_shortcuts: Vec::new(),
    }
}

fn reject_shared_or_installed(dir: &str, inventory: &Inventory) -> Result<(), String> {
    if let Some(reason) = forbidden_or_shared(dir) {
        return Err(reason);
    }
    if let Some(owner) = installed_owner(dir, inventory) {
        return Err(format!(
            "Ce dossier appartient à « {owner} », un programme installé. Passez par sa désinstallation — le désinstalleur d'origine défait ce que le retrait forcé ne peut pas."
        ));
    }
    Ok(())
}

/// Emplacements qui ne peuvent jamais être une cible : racine de lecteur, dossier
/// de Windows, ou l'un des dossiers partagés du profil et des zones (dont on
/// proposerait, sinon, la suppression entière). Les sous-dossiers, eux, passent :
/// `%LOCALAPPDATA%\Programs\MonApp` est un emplacement de portable légitime.
fn forbidden_or_shared(dir: &str) -> Option<String> {
    let low = canon(dir);
    if low.len() <= 3 {
        return Some("Une racine de lecteur ne peut pas être une cible.".into());
    }
    if let Some(windir) = env_canon("SystemRoot") {
        if low == windir || low.starts_with(&format!("{windir}\\")) {
            return Some("Un dossier de Windows ne peut pas être retiré.".into());
        }
    }
    if well_known_dirs().contains(&low) {
        return Some(
            "Cet emplacement est un dossier partagé (profil ou zone applicative), pas le dossier d'un programme.".into(),
        );
    }
    None
}

/// Un programme encore installé et sain possède ce dossier (ou vit dedans) :
/// intouchable en forcé. Les orphelins, eux, sont précisément la cible du mode.
fn installed_owner(dir: &str, inventory: &Inventory) -> Option<String> {
    let low = canon(dir);
    inventory.programs.iter().find_map(|p| {
        if p.orphan {
            return None;
        }
        let owned = p.install_dir.as_deref().map(canon).filter(|d| !d.is_empty())?;
        let overlaps = low == owned
            || low.starts_with(&format!("{owned}\\"))
            || owned.starts_with(&format!("{low}\\"));
        overlaps.then(|| p.name.clone())
    })
}

fn well_known_dirs() -> Vec<String> {
    let mut dirs: Vec<String> = ["ProgramFiles", "ProgramFiles(x86)", "ProgramData", "APPDATA", "LOCALAPPDATA", "USERPROFILE", "TEMP", "PUBLIC"]
        .iter()
        .filter_map(|v| env_canon(v))
        .collect();
    if let Some(appdata) = env_canon("APPDATA") {
        if let Some(parent) = Path::new(&appdata).parent() {
            dirs.push(canon(&parent.join("LocalLow").to_string_lossy()));
        }
    }
    if let Some(local) = env_canon("LOCALAPPDATA") {
        dirs.push(format!(r"{local}\programs"));
    }
    if let Some(profile) = env_canon("USERPROFILE") {
        for shell in ["Downloads", "Desktop", "Documents", "Music", "Pictures", "Videos", "Favorites", "Links", "Contacts", "Saved Games", "Searches", "OneDrive"] {
            dirs.push(format!(r"{profile}\{}", shell.to_lowercase()));
        }
    }
    if let Some(public) = env_canon("PUBLIC") {
        for shell in ["Desktop", "Documents", "Downloads", "Music", "Pictures", "Videos"] {
            dirs.push(format!(r"{public}\{}", shell.to_lowercase()));
        }
    }
    dirs
}

fn folder_named_after(dir: &str, identity: &str) -> bool {
    let folder = flatten(&leaf(dir));
    let app = flatten(identity);
    if folder.len() < 3 || app.len() < 3 {
        return false;
    }
    folder.contains(&app) || app.contains(&folder)
}

fn root_exes(dir: &str) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut exes: Vec<String> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")))
        .map(|p| p.to_string_lossy().to_string())
        .collect();
    exes.sort();
    exes
}

/// L'exe le plus représentatif pour lire l'identité : on écarte les
/// désinstalleurs, qui portent souvent leur propre nom, pas celui du programme.
fn first_root_exe(dir: &str) -> Option<String> {
    let exes = root_exes(dir);
    exes.iter().find(|p| !is_uninstaller(p)).or_else(|| exes.first()).cloned()
}

fn is_uninstaller(path: &str) -> bool {
    stem(path)
        .map(|s| s.to_lowercase())
        .is_some_and(|s| s.starts_with("unins") || s.contains("uninstall"))
}

fn stem(path: &str) -> Option<String> {
    Path::new(path).file_stem().map(|s| s.to_string_lossy().to_string())
}

fn leaf(dir: &str) -> String {
    Path::new(dir.trim_end_matches(['\\', '/']))
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| dir.to_string())
}

fn env_canon(var: &str) -> Option<String> {
    std::env::var(var).ok().map(|v| canon(&v)).filter(|v| !v.is_empty())
}

fn canon(path: &str) -> String {
    path.trim().to_lowercase().replace('/', "\\").trim_end_matches('\\').to_string()
}

fn flatten(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::Inventory;

    fn empty_inventory() -> Inventory {
        Inventory { programs: Vec::new(), warnings: Vec::new() }
    }

    #[test]
    fn dossier_portable_amorce_un_seed() {
        let base = std::env::temp_dir().join(format!("exerese-forced-{}", std::process::id()));
        let app = base.join("ScrCpy");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join("scrcpy.exe"), b"faux exe").unwrap();

        let seed = seed_from_path(&app.to_string_lossy(), &empty_inventory()).expect("seed");
        assert_eq!(seed.name, "ScrCpy"); // pas de bloc de version → nom du dossier
        assert_eq!(seed.install_dir.as_deref(), Some(app.to_string_lossy().as_ref()));
        assert_eq!(seed.executables.len(), 1);
        assert!(seed.registry_key.is_none());

        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn exe_pointe_remonte_au_dossier_a_son_nom() {
        let base = std::env::temp_dir().join(format!("exerese-forced-exe-{}", std::process::id()));
        let app = base.join("mytool");
        std::fs::create_dir_all(&app).unwrap();
        let exe = app.join("mytool.exe");
        std::fs::write(&exe, b"faux exe").unwrap();

        let seed = seed_from_path(&exe.to_string_lossy(), &empty_inventory()).expect("seed");
        assert_eq!(seed.install_dir.as_deref(), Some(app.to_string_lossy().as_ref()));

        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn exe_dans_dossier_fourre_tout_refuse() {
        let base = std::env::temp_dir().join(format!("exerese-forced-junk-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let exe = base.join("randomtool.exe");
        std::fs::write(&exe, b"faux exe").unwrap();
        // Le dossier ne porte pas le nom du programme → on refuse de le viser.
        assert!(seed_from_path(&exe.to_string_lossy(), &empty_inventory()).is_err());
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn zone_partagee_refusee() {
        if let Ok(appdata) = std::env::var("APPDATA") {
            assert!(seed_from_path(&appdata, &empty_inventory()).is_err());
        }
        if let Ok(profile) = std::env::var("USERPROFILE") {
            let downloads = format!(r"{profile}\Downloads");
            if std::path::Path::new(&downloads).is_dir() {
                assert!(seed_from_path(&downloads, &empty_inventory()).is_err());
            }
        }
    }

    #[test]
    fn folder_named_after_tolere_les_versions() {
        assert!(folder_named_after(r"D:\Portable\scrcpy-2.4", "scrcpy"));
        assert!(folder_named_after(r"D:\Apps\OBS", "OBS Studio"));
        assert!(!folder_named_after(r"D:\Tools", "Foobar"));
    }

    /// Sur inventaire réel : pointer le retrait forcé sur le dossier d'un
    /// programme encore installé doit être refusé — sa désinstallation native
    /// agit, jamais nous. La barrière la plus importante du mode.
    #[test]
    fn refuse_le_dossier_d_un_programme_installe() {
        let _serial = crate::testlock::serial();
        let inventory = crate::inventory::collect().expect("inventaire");
        let installed = inventory.programs.iter().find(|p| {
            !p.orphan && p.install_dir.as_deref().is_some_and(|d| Path::new(d).is_dir())
        });
        let Some(program) = installed else {
            println!("aucun programme installé résolu — test ignoré");
            return;
        };
        let dir = program.install_dir.clone().unwrap();
        match seed_from_path(&dir, &inventory) {
            Err(err) => {
                println!("refus attendu pour « {} » : {err}", program.name);
                assert!(err.contains("installé"));
            }
            Ok(_) => panic!("un programme installé doit être refusé en forcé"),
        }
    }

    /// Sur inventaire réel : un dossier portable fabriqué (hors inventaire) donne
    /// un seed exploitable, et le scan qui suit y retrouve le dossier comme
    /// résidu retirable — le chemin complet forced → scan qu'emprunte `scan_path`.
    #[test]
    fn portable_amorce_puis_retrouve_par_le_scan() {
        let _serial = crate::testlock::serial();
        let inventory = crate::inventory::collect().expect("inventaire");

        let base = std::env::temp_dir().join(format!("exerese-e2e-forced-{}", std::process::id()));
        let app = base.join("PortableWidget");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join("widget.exe"), b"faux exe").unwrap();

        let dir = app.to_string_lossy().to_string();
        let seed = seed_from_path(&dir, &inventory).expect("seed portable");
        assert_eq!(seed.install_dir.as_deref(), Some(dir.as_str()));

        let report = crate::scan::run(&seed, &inventory);
        assert!(
            report
                .residues
                .iter()
                .any(|r| r.path.eq_ignore_ascii_case(&dir) && r.protected.is_none()),
            "le scan doit retrouver le dossier portable comme résidu retirable"
        );

        std::fs::remove_dir_all(&base).ok();
    }
}
