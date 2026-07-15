//! Le finder de fichiers : le dossier d'installation d'abord, puis les zones
//! blanches de PROJECT.md, énumérées **superficiellement** (un seul niveau —
//! jamais de récursion qui matcherait la moitié du disque). Les points de
//! reparse ne sont jamais suivis (piège 12) et un dossier d'éditeur n'est
//! jamais proposé entier, seulement le sous-dossier de l'app.

use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

use super::name;
use super::score::{canon, Candidate, Context, Signal};
use super::{Category, ResidueKind, ScanSeed};

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

pub fn find(seed: &ScanSeed, ctx: &Context, out: &mut Vec<Candidate>) {
    // Le dossier d'installation resté en place : le résidu le plus certain.
    if let (Some(raw), Some(canon)) = (&seed.install_dir, &ctx.install_dir) {
        if Path::new(canon).is_dir() {
            let label = leaf(raw);
            out.push(
                Candidate::new(ResidueKind::Folder, Category::Files, raw.clone(), label)
                    .signal(Signal::IsInstallDir),
            );
        }
    }

    for var in ["ProgramFiles", "ProgramFiles(x86)", "ProgramData", "APPDATA", "LOCALAPPDATA"] {
        if let Some(root) = env_dir(var) {
            scan_zone(&root, ctx, out, false);
        }
    }
    if let Some(local) = env_dir("LOCALAPPDATA") {
        scan_zone(&local.join("Programs"), ctx, out, false);
    }
    if let Some(low) = local_low() {
        scan_zone(&low, ctx, out, false);
    }
    if let Some(profile) = env_dir("USERPROFILE") {
        scan_zone(&profile.join("Documents"), ctx, out, true);
        dotfolders(&profile, ctx, out);
    }
    if let Some(temp) = env_dir("TEMP") {
        temp_zone(&temp, ctx, out);
    }
}

/// Un niveau sous une racine de zone. Chaque enfant : soit il porte le nom du
/// programme (candidat), soit celui de l'éditeur (on descend au sous-dossier).
fn scan_zone(root: &Path, ctx: &Context, out: &mut Vec<Candidate>, user_data: bool) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        if is_reparse(&entry) {
            continue;
        }
        let path = entry.path();
        let low = canon(&path.to_string_lossy());
        let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());

        // Le dossier d'installation lui-même : proposé par `find`.
        if ctx.is_install_dir(&low) {
            continue;
        }
        // Un dossier qui contient (ou contenait) l'installation — l'éditeur ou la
        // racine du programme : jamais proposé entier tant qu'il vit, mais s'il est
        // resté **vide** (le désinstalleur en a retiré le contenu, ou le retrait
        // balaiera son sous-dossier) et porte le nom du programme ou de l'éditeur,
        // c'est une coquille sûre à retirer — rien à y perdre.
        if ctx.install_dir.as_deref().is_some_and(|d| under(d, &low)) {
            if is_dir {
                empty_install_root(&path, ctx, out, user_data);
                // Un dossier d'éditeur qui abrite (encore) l'installation peut
                // aussi abriter des frères résiduels au nom du programme
                // (`VideoLAN\VLC media player` à côté de `VideoLAN\VLC`).
                let name = leaf(&path.to_string_lossy());
                if ctx.distinctive_publisher().is_some_and(|p| name::match_name(p, &name).is_some()) {
                    descend_publisher(&path, ctx, out, user_data);
                }
            }
            continue;
        }

        let name = leaf(&path.to_string_lossy());
        if let Some(m) = name::match_name(&ctx.app, &name) {
            let kind = if is_dir { ResidueKind::Folder } else { ResidueKind::File };
            let mut c = Candidate::new(kind, Category::Files, path.to_string_lossy().to_string(), name.clone())
                .signal(Signal::Name(m))
                .compared(name);
            if ctx.inside_install_dir(&low) {
                c = c.signal(Signal::InsideInstallDir);
            }
            if user_data {
                c = c.at_most_doubtful();
            }
            out.push(c);
        } else if is_dir && ctx.distinctive_publisher().is_some_and(|p| name::match_name(p, &name).is_some()) {
            descend_publisher(&path, ctx, out, user_data);
        }
    }
}

/// Sous un dossier d'éditeur partagé, seuls les sous-dossiers au nom du
/// programme sont des résidus — le dossier de l'éditeur, lui, ne part que s'il
/// finit vide (phase 5).
fn descend_publisher(publisher_dir: &Path, ctx: &Context, out: &mut Vec<Candidate>, user_data: bool) {
    let Ok(entries) = std::fs::read_dir(publisher_dir) else {
        return;
    };
    for entry in entries.flatten() {
        if is_reparse(&entry) || !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let path = entry.path();
        let low = canon(&path.to_string_lossy());
        if ctx.is_install_dir(&low) {
            continue;
        }
        let name = leaf(&path.to_string_lossy());
        if let Some(m) = name::match_name(&ctx.app, &name) {
            let mut c = Candidate::new(
                ResidueKind::Folder,
                Category::Files,
                path.to_string_lossy().to_string(),
                name.clone(),
            )
            .signal(Signal::Name(m))
            .signal(Signal::PublisherFolder)
            .compared(name);
            if user_data {
                c = c.at_most_doubtful();
            }
            out.push(c);
        }
    }
}

/// Le dossier de premier niveau qui contenait l'installation, retrouvé vide :
/// une coquille laissée derrière quand le dossier d'installation résolu était un
/// sous-dossier (`VideoLAN\VLC`, `HiToolsDelivery\client`). Retenu seulement s'il
/// est **entièrement vide** (0 entrée — jamais un dossier qui abrite encore autre
/// chose, fût-ce le sous-dossier d'une autre app) et nommé d'après le programme
/// ou l'éditeur. Le retrait n'a rien à y perdre, d'où la présélection.
fn empty_install_root(path: &Path, ctx: &Context, out: &mut Vec<Candidate>, user_data: bool) {
    let name = leaf(&path.to_string_lossy());
    let Some(sig) = root_name_signal(&name, ctx) else {
        return;
    };
    if !is_empty_dir(path) {
        return;
    }
    let mut c = Candidate::new(
        ResidueKind::Folder,
        Category::Files,
        path.to_string_lossy().to_string(),
        name.clone(),
    )
    .signal(sig)
    .signal(Signal::EmptyInstallRoot)
    .compared(name);
    if user_data {
        c = c.at_most_doubtful();
    }
    out.push(c);
}

/// Le nom d'un dossier matche le programme (signal `Name`) ou, à défaut, son
/// éditeur (`PublisherName`, pour créditer la bonne source dans la preuve).
fn root_name_signal(name: &str, ctx: &Context) -> Option<Signal> {
    if let Some(m) = name::match_name(&ctx.app, name) {
        return Some(Signal::Name(m));
    }
    ctx.distinctive_publisher().and_then(|p| name::match_name(p, name)).map(Signal::PublisherName)
}

pub(super) fn is_empty_dir(path: &Path) -> bool {
    std::fs::read_dir(path).is_ok_and(|mut it| it.next().is_none())
}

/// Dossiers-point à la racine du profil (`.vscode`, `.gradle`…) : données de
/// configuration ou d'état, toujours Douteux. Le nom dérive du programme
/// (`.windsurf`) ou, à défaut, de l'éditeur (`.codeium`, où Windsurf — publié par
/// Codeium — range ses données IA) : même famille de résidu, la preuve crédite
/// alors l'éditeur.
fn dotfolders(profile: &Path, ctx: &Context, out: &mut Vec<Candidate>) {
    let Ok(entries) = std::fs::read_dir(profile) else {
        return;
    };
    for entry in entries.flatten() {
        if is_reparse(&entry) || !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let Some(stem) = name.strip_prefix('.').filter(|s| !s.is_empty()) else {
            continue;
        };
        let Some(signal) = root_name_signal(stem, ctx) else {
            continue;
        };
        let compared = stem.to_string();
        out.push(
            Candidate::new(
                ResidueKind::Folder,
                Category::Files,
                entry.path().to_string_lossy().to_string(),
                name,
            )
            .signal(signal)
            .compared(compared)
            .at_most_doubtful(),
        );
    }
}

/// %TEMP% : sur correspondance de nom uniquement (rien n'y pointe vers le
/// dossier d'installation), fichiers comme dossiers.
fn temp_zone(root: &Path, ctx: &Context, out: &mut Vec<Candidate>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        if is_reparse(&entry) {
            continue;
        }
        let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
        let name = entry.file_name().to_string_lossy().to_string();
        if let Some(m) = name::match_name(&ctx.app, &name) {
            let kind = if is_dir { ResidueKind::Folder } else { ResidueKind::File };
            out.push(
                Candidate::new(kind, Category::Files, entry.path().to_string_lossy().to_string(), name.clone())
                    .signal(Signal::Name(m))
                    .compared(name),
            );
        }
    }
}

fn is_reparse(entry: &std::fs::DirEntry) -> bool {
    entry.metadata().is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

fn under(child_lower: &str, ancestor_lower: &str) -> bool {
    child_lower.starts_with(&format!("{ancestor_lower}\\"))
}

fn leaf(path: &str) -> String {
    Path::new(path.trim_end_matches(['\\', '/']))
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string())
}

fn env_dir(var: &str) -> Option<PathBuf> {
    std::env::var(var).ok().map(PathBuf::from).filter(|p| p.is_dir())
}

fn local_low() -> Option<PathBuf> {
    let appdata = std::env::var("APPDATA").ok()?;
    Path::new(&appdata).parent().map(|p| p.join("LocalLow")).filter(|p| p.is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{Confidence, ScanSeed};

    fn seed_for(root: &Path) -> ScanSeed {
        ScanSeed {
            name: root.file_name().unwrap().to_string_lossy().into_owned(),
            publisher: None,
            // Le dossier d'installation résolu était un sous-dossier, aujourd'hui
            // disparu (le désinstalleur l'a vidé) : c'est le cas de Gap 1.
            install_dir: Some(root.join("client").to_string_lossy().into_owned()),
            registry_key: None,
            executables: Vec::new(),
            captured_shortcuts: Vec::new(),
        }
    }

    #[test]
    fn propose_le_dossier_racine_reste_vide() {
        let _serial = crate::testlock::serial();
        let root = env_dir("LOCALAPPDATA").expect("LOCALAPPDATA").join(format!("ExereseGap1Vide-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap(); // vide

        let inventory = crate::inventory::collect().expect("inventaire");
        let report = crate::scan::run(&seed_for(&root), &inventory);
        let root_s = root.to_string_lossy().to_string();
        let outcome = report
            .residues
            .iter()
            .find(|r| r.path.eq_ignore_ascii_case(&root_s))
            .map(|r| (r.confidence, r.protected.is_none(), r.evidence.clone()));

        std::fs::remove_dir_all(&root).ok();

        let (confidence, unprotected, evidence) = outcome.expect("le dossier racine vide doit être proposé");
        assert_eq!(confidence, Confidence::TresSur, "nom + coquille vide");
        assert!(unprotected);
        assert!(evidence.iter().any(|e| e.contains("resté vide")), "preuve : {evidence:?}");
    }

    #[test]
    fn ne_propose_jamais_un_dossier_racine_non_vide() {
        let _serial = crate::testlock::serial();
        let root = env_dir("LOCALAPPDATA").expect("LOCALAPPDATA").join(format!("ExereseGap1Plein-{}", std::process::id()));
        let other = root.join("une-autre-app");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("keep.bin"), b"x").unwrap(); // abrite encore quelque chose

        let inventory = crate::inventory::collect().expect("inventaire");
        let report = crate::scan::run(&seed_for(&root), &inventory);
        let root_s = root.to_string_lossy().to_string();
        let proposed = report.residues.iter().any(|r| r.path.eq_ignore_ascii_case(&root_s));

        std::fs::remove_dir_all(&root).ok();

        assert!(!proposed, "un dossier qui abrite encore autre chose ne doit jamais être proposé entier");
    }

    /// Gap 2 : un dossier-point nommé d'après l'éditeur (`.codeium` pour Windsurf,
    /// publié par Codeium) est proposé — Douteux, jamais présélectionné —, la
    /// preuve créditant l'éditeur. Le nom du programme, lui, ne matche pas.
    #[test]
    fn dotfolder_au_nom_de_l_editeur_est_propose() {
        let _serial = crate::testlock::serial();
        let profile = env_dir("USERPROFILE").expect("USERPROFILE");
        let publisher = format!("Exeresepub{}", std::process::id());
        let dot = profile.join(format!(".{}", publisher.to_lowercase()));
        std::fs::create_dir_all(&dot).unwrap();

        let seed = ScanSeed {
            name: "Programme Sans Rapport".into(),
            publisher: Some(publisher.clone()),
            install_dir: None,
            registry_key: None,
            executables: Vec::new(),
            captured_shortcuts: Vec::new(),
        };
        let inventory = crate::inventory::collect().expect("inventaire");
        let report = crate::scan::run(&seed, &inventory);
        let dot_s = dot.to_string_lossy().to_string();
        let found = report
            .residues
            .iter()
            .find(|r| r.path.eq_ignore_ascii_case(&dot_s))
            .map(|r| (r.confidence, r.evidence.clone()));

        std::fs::remove_dir_all(&dot).ok();

        let (confidence, evidence) = found.expect("le dossier-point au nom de l'éditeur doit être proposé");
        assert_eq!(confidence, Confidence::Douteux, "config/état — jamais présélectionné");
        assert!(evidence.iter().any(|e| e.contains("éditeur")), "la preuve crédite l'éditeur : {evidence:?}");
    }
}
