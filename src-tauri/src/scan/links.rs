//! Le finder de raccourcis : menu Démarrer, Bureau et SendTo. Un .lnk est un
//! résidu s'il pointe encore dans le dossier d'installation, ou s'il en porte
//! le nom. Un raccourci déjà relevé par l'instantané qui traîne encore est un
//! aveu clair que le désinstalleur n'a pas fini son travail.

use super::name;
use super::score::{canon, Candidate, Context, Signal};
use super::{Category, ResidueKind, ScanSeed};
use crate::shortcuts;

pub fn find(seed: &ScanSeed, ctx: &Context, out: &mut Vec<Candidate>) {
    for sc in shortcuts::all_shortcuts() {
        let lnk = sc.lnk.to_string_lossy().to_string();
        let into_dir = ctx.inside_install_dir(&canon(&sc.target));
        let stem = sc.lnk.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let name_match = name::match_name(&ctx.app, &stem);

        if !into_dir && name_match.is_none() {
            continue;
        }

        let label = sc.lnk.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or(stem.clone());
        let mut c = Candidate::new(ResidueKind::Shortcut, Category::Shortcuts, lnk.clone(), label);
        if into_dir {
            c = c.signal(Signal::ShortcutIntoDir);
        }
        if let Some(m) = name_match {
            c = c.signal(Signal::Name(m)).compared(stem);
        }
        if seed.captured_shortcuts.contains(&lnk.to_lowercase()) {
            c = c.signal(Signal::InSnapshot);
        }
        out.push(c);
    }
    empty_menu_folders(ctx, out);
}

/// Le dossier de menu Démarrer au nom du programme, resté **vide** : les bons
/// désinstalleurs retirent leurs .lnk mais oublient souvent leur dossier. Vide
/// (0 entrée) et nommé d'après l'app, il n'y a rien à y perdre.
fn empty_menu_folders(ctx: &Context, out: &mut Vec<Candidate>) {
    for root in shortcuts::start_menu_roots() {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            let Some(m) = name::match_name(&ctx.app, &name) else {
                continue;
            };
            if !super::files::is_empty_dir(&entry.path()) {
                continue;
            }
            out.push(
                Candidate::new(
                    ResidueKind::Folder,
                    Category::Shortcuts,
                    entry.path().to_string_lossy().to_string(),
                    name.clone(),
                )
                .signal(Signal::Name(m))
                .signal(Signal::EmptyInstallRoot)
                .compared(name),
            );
        }
    }
}
