//! Le finder de raccourcis : menu Démarrer, Bureau et SendTo. Un .lnk est un
//! résidu s'il pointe encore dans le dossier d'installation, ou s'il en porte
//! le nom. Un raccourci déjà relevé par l'instantané qui traîne encore est un
//! aveu clair que le désinstalleur n'a pas fini son travail.
//!
//! Le finder est pur : il lit les raccourcis à travers `super::env::Shortcuts`.
//! La résolution réelle (COM/IShellLinkW pour les cibles, dossier connu pour le
//! Bureau déplacé par OneDrive) vit dans `LiveShortcuts`, ici même car trop
//! lourde pour le joint générique — un `ShortcutFixture` la rejoue en test.

use super::env::{LinkInfo, MenuFolder, Shortcuts};
use super::name;
use super::score::{canon, Candidate, Context, Signal};
use super::{Category, ResidueKind, ScanSeed};

pub fn find(sc: &dyn Shortcuts, seed: &ScanSeed, ctx: &Context, out: &mut Vec<Candidate>) {
    for link in sc.resolved() {
        let lnk = link.lnk.to_string_lossy().to_string();
        let into_dir = ctx.inside_install_dir(&canon(&link.target));
        let stem = link.lnk.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let name_match = name::match_name(&ctx.app, &stem);

        if !into_dir && name_match.is_none() {
            continue;
        }

        let label = link.lnk.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| stem.clone());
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
    empty_menu_folders(sc, ctx, out);
}

/// Le dossier de menu Démarrer au nom du programme, resté **vide** : les bons
/// désinstalleurs retirent leurs .lnk mais oublient souvent leur dossier. Vide
/// (0 entrée) et nommé d'après l'app, il n'y a rien à y perdre.
fn empty_menu_folders(sc: &dyn Shortcuts, ctx: &Context, out: &mut Vec<Candidate>) {
    for folder in sc.menu_folders() {
        let Some(m) = name::match_name(&ctx.app, &folder.name) else {
            continue;
        };
        if !folder.is_empty {
            continue;
        }
        out.push(
            Candidate::new(
                ResidueKind::Folder,
                Category::Shortcuts,
                folder.path.to_string_lossy().to_string(),
                folder.name.clone(),
            )
            .signal(Signal::Name(m))
            .signal(Signal::EmptyInstallRoot)
            .compared(folder.name),
        );
    }
}

// --- Le provider réel : COM (.lnk) + dossiers de menu ------------------------

pub struct LiveShortcuts;

impl Shortcuts for LiveShortcuts {
    fn resolved(&self) -> Vec<LinkInfo> {
        crate::shortcuts::all_shortcuts()
            .into_iter()
            .map(|s| LinkInfo { lnk: s.lnk, target: s.target })
            .collect()
    }

    fn menu_folders(&self) -> Vec<MenuFolder> {
        let mut out = Vec::new();
        for root in crate::shortcuts::start_menu_roots() {
            let Ok(entries) = std::fs::read_dir(&root) else {
                continue;
            };
            for entry in entries.flatten() {
                if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                    continue;
                }
                let path = entry.path();
                let is_empty = std::fs::read_dir(&path).is_ok_and(|mut it| it.next().is_none());
                out.push(MenuFolder {
                    name: entry.file_name().to_string_lossy().to_string(),
                    path,
                    is_empty,
                });
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::env::ShortcutFixture;
    use crate::scan::score::finalize;
    use crate::scan::{Confidence, Guard, Residue};

    fn residues(seed: &ScanSeed, sc: &dyn Shortcuts) -> Vec<Residue> {
        let ctx = Context::new(seed);
        let inventory = crate::inventory::Inventory { programs: Vec::new(), warnings: Vec::new() };
        let guard = Guard::new(seed, &inventory);
        let mut candidates = Vec::new();
        find(sc, seed, &ctx, &mut candidates);
        candidates.into_iter().filter_map(|c| finalize(c, &ctx, &guard)).collect()
    }

    /// Chemins sur un lecteur fictif : hors de toute zone réelle, aucun veto
    /// machine ne s'en mêle — le finder est jugé seul.
    fn seed(captured: &[&str]) -> ScanSeed {
        ScanSeed {
            name: "LinkApp".into(),
            publisher: None,
            install_dir: Some(r"Q:\pf\LinkApp".into()),
            registry_key: None,
            executables: Vec::new(),
            captured_shortcuts: captured.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn find_path<'a>(residues: &'a [Residue], path: &str) -> Option<&'a Residue> {
        residues.iter().find(|r| r.path.eq_ignore_ascii_case(path))
    }

    /// Les trois signaux d'un raccourci se composent : renvoi au dossier (90),
    /// nom (exact 70 / dérivé 30) et présence à l'instantané (80). Un raccourci
    /// qui ne pointe pas dans le dossier et ne porte pas le nom est écarté.
    #[test]
    fn les_signaux_du_raccourci_se_composent() {
        // Readme est le seul relevé par l'instantané.
        let sc = ShortcutFixture::new()
            .link(r"Q:\menu\LinkApp.lnk", r"Q:\pf\LinkApp\app.exe")
            .link(r"Q:\menu\LinkApp Helper.lnk", r"Q:\pf\LinkApp\helper.exe")
            .link(r"Q:\menu\Readme.lnk", r"Q:\pf\LinkApp\readme.txt")
            .link(r"Q:\menu\Unrelated.lnk", r"Q:\other\thing.exe");

        let r = residues(&seed(&[r"q:\menu\readme.lnk"]), &sc);

        let exact = find_path(&r, r"Q:\menu\LinkApp.lnk").expect("le raccourci au nom exact");
        assert_eq!(exact.score, 160, "renvoi (90) + nom exact (70), hors instantané");
        assert_eq!(exact.confidence, Confidence::TresSur);
        assert!(exact.evidence.iter().any(|e| e.contains("Raccourci vers le dossier")));
        assert!(exact.evidence.iter().any(|e| e.contains("Nom identique")));

        let helper = find_path(&r, r"Q:\menu\LinkApp Helper.lnk").expect("le raccourci au nom dérivé");
        assert_eq!(helper.score, 120, "renvoi (90) + nom dérivé (30)");

        let readme = find_path(&r, r"Q:\menu\Readme.lnk").expect("le raccourci relevé à l'instantané");
        assert_eq!(readme.score, 170, "renvoi (90) + instantané (80), sans nom");
        assert!(readme.evidence.iter().any(|e| e.contains("Déjà relevé")));

        assert!(find_path(&r, r"Q:\menu\Unrelated.lnk").is_none(), "ni renvoi ni nom : jamais proposé");
        assert_eq!(r.len(), 3);
    }

    /// Un dossier de menu au nom du programme, resté **vide**, est proposé (Très
    /// sûr) ; le même dossier encore peuplé ne l'est pas, ni un dossier vide au
    /// nom étranger — le lien est le nom, la condition est la vacuité.
    #[test]
    fn le_dossier_de_menu_vide_au_nom_du_programme_sort_seul() {
        let sc = ShortcutFixture::new()
            .menu_folder(r"Q:\startmenu\LinkApp", true)
            .menu_folder(r"Q:\startmenu\LinkApp Extras", false)
            .menu_folder(r"Q:\startmenu\Accessoires", true);

        let r = residues(&seed(&[]), &sc);

        let empty = find_path(&r, r"Q:\startmenu\LinkApp").expect("la coquille de menu vide");
        assert_eq!(empty.kind, ResidueKind::Folder);
        assert_eq!(empty.category, Category::Shortcuts);
        assert_eq!(empty.confidence, Confidence::TresSur, "nom (70) + coquille vide (80)");
        assert!(empty.evidence.iter().any(|e| e.contains("resté vide")));

        assert!(find_path(&r, r"Q:\startmenu\LinkApp Extras").is_none(), "un dossier encore peuplé est épargné");
        assert!(find_path(&r, r"Q:\startmenu\Accessoires").is_none(), "un dossier vide au nom étranger est ignoré");
        assert_eq!(r.len(), 1);
    }
}
