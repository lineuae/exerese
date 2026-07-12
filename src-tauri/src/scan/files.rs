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

        // Le dossier d'installation, ou un dossier qui le contient (l'éditeur,
        // la zone) : déjà couvert, jamais proposé entier.
        if ctx.is_install_dir(&low) || ctx.install_dir.as_deref().is_some_and(|d| under(d, &low)) {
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

/// Dossiers-point à la racine du profil (`.vscode`, `.gradle`…) : données de
/// configuration, toujours Douteux.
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
        if let Some(m) = name::match_name(&ctx.app, stem) {
            let compared = stem.to_string();
            out.push(
                Candidate::new(
                    ResidueKind::Folder,
                    Category::Files,
                    entry.path().to_string_lossy().to_string(),
                    name,
                )
                .signal(Signal::Name(m))
                .compared(compared)
                .at_most_doubtful(),
            );
        }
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
