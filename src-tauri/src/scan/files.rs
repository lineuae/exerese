//! Le finder de fichiers : le dossier d'installation d'abord, puis les zones
//! blanches de PROJECT.md, énumérées **superficiellement** (un seul niveau —
//! jamais de récursion qui matcherait la moitié du disque). Les points de
//! reparse ne sont jamais suivis (piège 12) et un dossier d'éditeur n'est
//! jamais proposé entier, seulement le sous-dossier de l'app.
//!
//! Tout l'accès disque passe par le joint d'environnement (`super::env`) :
//! `LiveFileSystem` en production, un `FsFixture` en mémoire pour les tests.

use std::path::Path;

use super::env::FileSystem;
use super::name;
use super::score::{canon, Candidate, Context, Signal};
use super::{Category, ResidueKind, ScanSeed};

pub fn find(fs: &dyn FileSystem, seed: &ScanSeed, ctx: &Context, out: &mut Vec<Candidate>) {
    // Le dossier d'installation resté en place : le résidu le plus certain.
    if let (Some(raw), Some(canon)) = (&seed.install_dir, &ctx.install_dir) {
        if fs.is_dir(Path::new(canon)) {
            let label = leaf(raw);
            out.push(
                Candidate::new(ResidueKind::Folder, Category::Files, raw.clone(), label)
                    .signal(Signal::IsInstallDir),
            );
        }
    }

    for var in ["ProgramFiles", "ProgramFiles(x86)", "ProgramData", "APPDATA", "LOCALAPPDATA"] {
        if let Some(root) = fs.var(var) {
            scan_zone(fs, &root, ctx, out, false);
        }
    }
    if let Some(local) = fs.var("LOCALAPPDATA") {
        scan_zone(fs, &local.join("Programs"), ctx, out, false);
    }
    if let Some(appdata) = fs.var("APPDATA") {
        if let Some(parent) = appdata.parent() {
            scan_zone(fs, &parent.join("LocalLow"), ctx, out, false);
        }
    }
    if let Some(profile) = fs.var("USERPROFILE") {
        scan_zone(fs, &profile.join("Documents"), ctx, out, true);
        dotfolders(fs, &profile, ctx, out);
    }
    if let Some(temp) = fs.var("TEMP") {
        temp_zone(fs, &temp, ctx, out);
    }
}

/// Un niveau sous une racine de zone. Chaque enfant : soit il porte le nom du
/// programme (candidat), soit celui de l'éditeur (on descend au sous-dossier).
fn scan_zone(fs: &dyn FileSystem, root: &Path, ctx: &Context, out: &mut Vec<Candidate>, user_data: bool) {
    let Some(entries) = fs.read_dir(root) else {
        return;
    };
    for entry in entries {
        if entry.is_reparse {
            continue;
        }
        let low = canon(&entry.path.to_string_lossy());
        let is_dir = entry.is_dir;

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
                empty_install_root(fs, &entry.path, ctx, out, user_data);
                // Un dossier d'éditeur qui abrite (encore) l'installation peut
                // aussi abriter des frères résiduels au nom du programme
                // (`VideoLAN\VLC media player` à côté de `VideoLAN\VLC`).
                if ctx.distinctive_publisher().is_some_and(|p| name::match_name(p, &entry.name).is_some()) {
                    descend_publisher(fs, &entry.path, ctx, out, user_data);
                }
            }
            continue;
        }

        let name = entry.name.clone();
        if let Some(m) = name::match_name(&ctx.app, &name) {
            let kind = if is_dir { ResidueKind::Folder } else { ResidueKind::File };
            let mut c = Candidate::new(kind, Category::Files, entry.path.to_string_lossy().to_string(), name.clone())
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
            descend_publisher(fs, &entry.path, ctx, out, user_data);
        }
    }
}

/// Sous un dossier d'éditeur partagé, seuls les sous-dossiers au nom du
/// programme sont des résidus — le dossier de l'éditeur, lui, ne part que s'il
/// finit vide (phase 5).
fn descend_publisher(fs: &dyn FileSystem, publisher_dir: &Path, ctx: &Context, out: &mut Vec<Candidate>, user_data: bool) {
    let Some(entries) = fs.read_dir(publisher_dir) else {
        return;
    };
    for entry in entries {
        if entry.is_reparse || !entry.is_dir {
            continue;
        }
        let low = canon(&entry.path.to_string_lossy());
        if ctx.is_install_dir(&low) {
            continue;
        }
        let name = entry.name.clone();
        if let Some(m) = name::match_name(&ctx.app, &name) {
            let mut c = Candidate::new(
                ResidueKind::Folder,
                Category::Files,
                entry.path.to_string_lossy().to_string(),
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
fn empty_install_root(fs: &dyn FileSystem, path: &Path, ctx: &Context, out: &mut Vec<Candidate>, user_data: bool) {
    let name = leaf(&path.to_string_lossy());
    let Some(sig) = root_name_signal(&name, ctx) else {
        return;
    };
    if !fs.read_dir(path).is_some_and(|e| e.is_empty()) {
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

/// Un dossier réellement vide (0 entrée) — jamais un dossier illisible. Reste une
/// lecture directe pour le finder de raccourcis, qui n'est pas encore passé au
/// joint. Le caller a déjà écarté les points de reparse.
pub(super) fn is_empty_dir(path: &Path) -> bool {
    std::fs::read_dir(path).is_ok_and(|mut it| it.next().is_none())
}

/// Dossiers-point à la racine du profil (`.vscode`, `.gradle`…) : données de
/// configuration ou d'état, toujours Douteux. Le nom dérive du programme
/// (`.windsurf`) ou, à défaut, de l'éditeur (`.codeium`, où Windsurf — publié par
/// Codeium — range ses données IA) : même famille de résidu, la preuve crédite
/// alors l'éditeur.
fn dotfolders(fs: &dyn FileSystem, profile: &Path, ctx: &Context, out: &mut Vec<Candidate>) {
    let Some(entries) = fs.read_dir(profile) else {
        return;
    };
    for entry in entries {
        if entry.is_reparse || !entry.is_dir {
            continue;
        }
        let name = entry.name.clone();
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
                entry.path.to_string_lossy().to_string(),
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
fn temp_zone(fs: &dyn FileSystem, root: &Path, ctx: &Context, out: &mut Vec<Candidate>) {
    let Some(entries) = fs.read_dir(root) else {
        return;
    };
    for entry in entries {
        if entry.is_reparse {
            continue;
        }
        let is_dir = entry.is_dir;
        let name = entry.name.clone();
        if let Some(m) = name::match_name(&ctx.app, &name) {
            let kind = if is_dir { ResidueKind::Folder } else { ResidueKind::File };
            out.push(
                Candidate::new(kind, Category::Files, entry.path.to_string_lossy().to_string(), name.clone())
                    .signal(Signal::Name(m))
                    .compared(name),
            );
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{Confidence, ScanSeed};

    // ---- Palier hermétique : le finder rejoué sur un disque en mémoire. ----

    use crate::scan::env::FsFixture;
    use crate::scan::score::finalize;
    use crate::scan::{Guard, Residue};

    fn residues(seed: &ScanSeed, fs: &dyn FileSystem) -> Vec<Residue> {
        let ctx = Context::new(seed);
        let inventory = crate::inventory::Inventory { programs: Vec::new(), warnings: Vec::new() };
        let guard = Guard::new(seed, &inventory);
        let mut candidates = Vec::new();
        find(fs, seed, &ctx, &mut candidates);
        candidates.into_iter().filter_map(|c| finalize(c, &ctx, &guard)).collect()
    }

    fn find_path<'a>(residues: &'a [Residue], path: &str) -> Option<&'a Residue> {
        residues.iter().find(|r| r.path.eq_ignore_ascii_case(path))
    }

    /// Le finder rejoué sur un parc de zones reconstitué : dossier d'installation,
    /// dossier de configuration sous %APPDATA%, sous-dossier sous l'éditeur, données
    /// utilisateur (plafonnées), dossier-point. Chemins sur un lecteur fictif, hors
    /// de toute zone réelle : aucun veto machine ne s'en mêle.
    #[test]
    fn rapport_deterministe_sur_des_zones_reconstituees() {
        let seed = ScanSeed {
            name: "ExereseFsApp".into(),
            publisher: Some("ExeresePub".into()),
            install_dir: Some(r"Q:\pf\ExereseFsApp".into()),
            registry_key: None,
            executables: Vec::new(),
            captured_shortcuts: Vec::new(),
        };
        let fs = FsFixture::new()
            .var("ProgramFiles", r"Q:\pf")
            .var("APPDATA", r"Q:\appdata")
            .var("LOCALAPPDATA", r"Q:\lad")
            .var("USERPROFILE", r"Q:\profile")
            .var("TEMP", r"Q:\temp")
            .dir(r"Q:\pf\ExereseFsApp")
            .dir(r"Q:\appdata\ExereseFsApp")
            .dir(r"Q:\lad\ExeresePub\ExereseFsApp")
            .dir(r"Q:\profile\Documents\ExereseFsApp")
            .dir(r"Q:\profile\.exeresefsapp")
            .file(r"Q:\temp\ExereseFsApp.tmp");

        let r = residues(&seed, &fs);

        let install = find_path(&r, r"Q:\pf\ExereseFsApp").expect("le dossier d'installation");
        assert_eq!(install.confidence, Confidence::TresSur);
        assert!(install.evidence.iter().any(|e| e.contains("dossier d'installation")));

        let appdata = find_path(&r, r"Q:\appdata\ExereseFsApp").expect("le dossier de config");
        assert_eq!(appdata.confidence, Confidence::Sur, "nom exact seul");

        let helper =
            find_path(&r, r"Q:\lad\ExeresePub\ExereseFsApp").expect("le sous-dossier sous l'éditeur");
        assert_eq!(helper.confidence, Confidence::TresSur, "nom exact + dossier d'éditeur");
        assert!(helper.evidence.iter().any(|e| e.contains("éditeur")));

        let documents = find_path(&r, r"Q:\profile\Documents\ExereseFsApp").expect("les données utilisateur");
        assert_eq!(documents.confidence, Confidence::Douteux, "données utilisateur — plafonnées");

        let dot = find_path(&r, r"Q:\profile\.exeresefsapp").expect("le dossier-point");
        assert_eq!(dot.confidence, Confidence::Douteux);

        let tmp = find_path(&r, r"Q:\temp\ExereseFsApp.tmp").expect("le fichier sous %TEMP%");
        assert_eq!(tmp.kind, ResidueKind::File, "un fichier, pas un dossier");

        // Le dossier de l'éditeur lui-même n'est jamais proposé entier.
        assert!(find_path(&r, r"Q:\lad\ExeresePub").is_none());
    }

    /// Gap 1 hermétique : le dossier de l'éditeur resté **vide** après une
    /// désinstallation (son sous-dossier d'installation retiré) est proposé Très
    /// sûr ; une jonction posée dans une zone n'est jamais suivie ni proposée.
    #[test]
    fn coquille_vide_proposee_jonction_ignoree() {
        let seed = ScanSeed {
            name: "ExereseFsApp".into(),
            publisher: Some("ExeresePub".into()),
            // Résolu à un sous-dossier aujourd'hui disparu : la racine éditeur reste vide.
            install_dir: Some(r"Q:\lad\ExeresePub\ExereseFsApp".into()),
            registry_key: None,
            executables: Vec::new(),
            captured_shortcuts: Vec::new(),
        };
        let fs = FsFixture::new()
            .var("LOCALAPPDATA", r"Q:\lad")
            .var("APPDATA", r"Q:\appdata")
            .dir(r"Q:\lad\ExeresePub") // vide (aucun enfant)
            .junction(r"Q:\appdata\ExereseFsApp"); // point de reparse au nom du programme

        let r = residues(&seed, &fs);

        let shell = find_path(&r, r"Q:\lad\ExeresePub").expect("la coquille éditeur vide");
        assert_eq!(shell.confidence, Confidence::TresSur);
        assert!(shell.evidence.iter().any(|e| e.contains("resté vide")));

        assert!(
            find_path(&r, r"Q:\appdata\ExereseFsApp").is_none(),
            "une jonction ne doit jamais être suivie ni proposée"
        );
    }

    // ---- Palier machine : de vrais dossiers jetables, sérialisés. ----

    fn env_dir(var: &str) -> Option<std::path::PathBuf> {
        std::env::var(var).ok().map(std::path::PathBuf::from).filter(|p| p.is_dir())
    }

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
