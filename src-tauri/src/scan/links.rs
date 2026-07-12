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
}
