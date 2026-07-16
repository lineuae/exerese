//! Scoring par faisceau d'indices — jamais un match binaire. Chaque candidat
//! accumule des signaux pondérés ; la somme donne un palier de confiance, et
//! chaque signal porte sa preuve en français, telle que la revue l'affichera.
//!
//! Les poids sont volontairement en clair : c'est le corpus réel (TODO.md
//! phase 3) qui les calibre, pas une intuition.

use super::name::{self, Name, NameMatch};
use super::veto::Guard;
use super::{Category, Confidence, Residue, ResidueKind, ScanSeed};

const IS_INSTALL_DIR: i32 = 120;
const INSIDE_INSTALL_DIR: i32 = 100;
// Le dossier de premier niveau qui contenait l'installation, retrouvé vide : très
// proche du dossier d'installation lui-même, et sans le moindre risque (rien à y
// perdre). Combiné au nom, il présélectionne.
const EMPTY_INSTALL_ROOT: i32 = 80;
const UNINSTALL_KEY: i32 = 100;
const VALUE_INTO_DIR: i32 = 90;
const SHORTCUT_INTO_DIR: i32 = 90;
const IN_SNAPSHOT: i32 = 80;
const NAME_EXACT: i32 = 70;
const EXE_NAME: i32 = 65;
const PUBLISHER_FOLDER: i32 = 35;
const NAME_CONTAINS: i32 = 30;
const NAME_CLOSE_MAX: f32 = 45.0;
const RIVAL_PENALTY: i32 = -60;
// Un objet système (service, tâche, règle) n'est retenu que si son exécutable
// vit dans le dossier d'installation : un lien fort, donc Très sûr. La
// présélection l'exclut malgré tout (retrait définitif — décision explicite).
const SYSTEM_OBJECT: i32 = 110;
// Une valeur `.ext\OpenWithProgids` nommée d'après un ProgID retenu pour le
// programme : le pointeur « Ouvrir avec » qui survit au ProgID lui-même. Le lien
// est précis (nom de ProgID exact), d'où Sûr — mais délibérément **sous** le seuil
// de présélection : son sort suit celui du ProgID, laissé à l'utilisateur par la
// revue, plutôt que de retirer seul un pointeur vers une clé qu'on garderait.
const OPEN_WITH_PROGID: i32 = 90;

const FLOOR: i32 = 30;
const SUR: i32 = 60;
const TRES_SUR: i32 = 100;

/// Tout ce dont finders et scoring ont besoin sur le programme visé, calculé
/// une fois : nom normalisé, éditeur, dossier canonique, exécutables.
pub struct Context {
    pub app: Name,
    pub name_raw: String,
    pub publisher_raw: Option<String>,
    pub publisher: Option<Name>,
    pub install_dir: Option<String>,
    install_prefix: Option<String>,
    pub exe_names: Vec<String>,
    pub exe_paths: Vec<String>,
    pub registry_key: Option<String>,
}

impl Context {
    pub fn new(seed: &ScanSeed) -> Context {
        let install_dir = seed.install_dir.as_deref().map(canon).filter(|d| !d.is_empty());
        let install_prefix = install_dir.as_ref().map(|d| format!("{d}\\"));
        let exe_names = seed
            .executables
            .iter()
            .filter_map(|p| std::path::Path::new(p).file_name())
            .map(|n| n.to_string_lossy().to_lowercase())
            .collect();
        Context {
            app: name::normalize(&seed.name),
            name_raw: seed.name.clone(),
            publisher_raw: seed.publisher.clone(),
            publisher: seed.publisher.as_deref().map(name::normalize),
            install_dir,
            install_prefix,
            exe_names,
            exe_paths: seed.executables.iter().map(|p| p.to_lowercase()).collect(),
            registry_key: seed.registry_key.clone(),
        }
    }

    pub fn is_install_dir(&self, path_lower: &str) -> bool {
        self.install_dir.as_deref() == Some(path_lower)
    }

    pub fn inside_install_dir(&self, path_lower: &str) -> bool {
        self.is_install_dir(path_lower)
            || self.install_prefix.as_ref().is_some_and(|p| path_lower.starts_with(p))
    }

    /// L'éditeur, seulement s'il est assez distinctif pour matcher un dossier
    /// ou une clé (« Adobe » oui, « Microsoft » non).
    pub fn distinctive_publisher(&self) -> Option<&Name> {
        self.publisher.as_ref().filter(|p| p.allows_fuzzy())
    }
}

pub enum Signal {
    IsInstallDir,
    InsideInstallDir,
    /// Le dossier de premier niveau du programme (celui qui contenait le dossier
    /// d'installation), retrouvé **vide** : coquille laissée par la désinstallation.
    EmptyInstallRoot,
    ValueIntoDir,
    ShortcutIntoDir,
    InSnapshot,
    UninstallKey,
    ExeName,
    PublisherFolder,
    Name(NameMatch),
    /// Le candidat est nommé d'après l'éditeur, pas le programme (`VideoLAN.…`) :
    /// même poids qu'un nom, mais la preuve crédite l'éditeur, pas l'app.
    PublisherName(NameMatch),
    Rival(String),
    /// Objet système ; porte sa propre preuve (le finder connaît le type et le
    /// binaire), affichée telle quelle par la revue.
    SystemObject(String),
    /// Association enregistrée (ProgID, type de fichier, protocole URL) : porte sa
    /// preuve descriptive et **aucun poids**. La confiance vient du nom et du
    /// renvoi au dossier — jamais du seul fait d'exister sous `Classes`.
    Association(String),
    /// Valeur `.ext\OpenWithProgids` nommée d'après un ProgID du programme : le
    /// pointeur « Ouvrir avec » résiduel. Porte l'extension, pour la preuve.
    OpenWithProgid(String),
}

fn name_weight(m: &NameMatch) -> i32 {
    match m {
        NameMatch::Exact => NAME_EXACT,
        NameMatch::Contains => NAME_CONTAINS,
        NameMatch::Close(sim) => (sim * NAME_CLOSE_MAX) as i32,
    }
}

impl Signal {
    fn weight(&self) -> i32 {
        match self {
            Signal::IsInstallDir => IS_INSTALL_DIR,
            Signal::InsideInstallDir => INSIDE_INSTALL_DIR,
            Signal::EmptyInstallRoot => EMPTY_INSTALL_ROOT,
            Signal::ValueIntoDir => VALUE_INTO_DIR,
            Signal::ShortcutIntoDir => SHORTCUT_INTO_DIR,
            Signal::InSnapshot => IN_SNAPSHOT,
            Signal::UninstallKey => UNINSTALL_KEY,
            Signal::ExeName => EXE_NAME,
            Signal::PublisherFolder => PUBLISHER_FOLDER,
            Signal::Name(m) | Signal::PublisherName(m) => name_weight(m),
            Signal::Rival(_) => RIVAL_PENALTY,
            Signal::SystemObject(_) => SYSTEM_OBJECT,
            Signal::Association(_) => 0,
            Signal::OpenWithProgid(_) => OPEN_WITH_PROGID,
        }
    }

    fn evidence(&self, ctx: &Context) -> String {
        match self {
            Signal::IsInstallDir => {
                "Le dossier d'installation lui-même, laissé par le désinstalleur.".into()
            }
            Signal::InsideInstallDir => "Situé dans le dossier d'installation.".into(),
            Signal::EmptyInstallRoot => {
                "Dossier du programme resté vide après la désinstallation.".into()
            }
            Signal::ValueIntoDir => "Renvoie vers le dossier d'installation.".into(),
            Signal::ShortcutIntoDir => "Raccourci vers le dossier d'installation.".into(),
            Signal::InSnapshot => "Déjà relevé avant la désinstallation.".into(),
            Signal::UninstallKey => "Entrée de désinstallation restée orpheline.".into(),
            Signal::ExeName => "Nommé d'après un exécutable du programme.".into(),
            Signal::PublisherFolder => match &ctx.publisher_raw {
                Some(p) => format!("Sous le dossier de l'éditeur « {p} »."),
                None => "Sous le dossier de l'éditeur.".into(),
            },
            Signal::Name(NameMatch::Exact) => format!("Nom identique à « {} ».", ctx.name_raw),
            Signal::Name(NameMatch::Contains) => format!("Nom dérivé de « {} ».", ctx.name_raw),
            Signal::Name(NameMatch::Close(_)) => {
                format!("Nom très proche de « {} ».", ctx.name_raw)
            }
            Signal::PublisherName(m) => {
                let publisher = ctx.publisher_raw.as_deref().unwrap_or("l'éditeur");
                match m {
                    NameMatch::Exact => format!("Nom repris de l'éditeur « {publisher} »."),
                    NameMatch::Contains => format!("Nom dérivé de l'éditeur « {publisher} »."),
                    NameMatch::Close(_) => format!("Nom proche de l'éditeur « {publisher} »."),
                }
            }
            Signal::Rival(other) => {
                format!("À vérifier : proche d'un autre programme installé, « {other} ».")
            }
            Signal::SystemObject(evidence) => evidence.clone(),
            Signal::Association(evidence) => evidence.clone(),
            Signal::OpenWithProgid(ext) => {
                format!("Association « Ouvrir avec » du type « {ext} », vers un identifiant du programme.")
            }
        }
    }
}

/// Un résidu proposé par un finder, avant décision. Fluide pour garder les
/// finders lisibles.
pub struct Candidate {
    kind: ResidueKind,
    category: Category,
    path: String,
    label: String,
    value_name: Option<String>,
    signals: Vec<Signal>,
    match_text: Option<String>,
    cap: Option<Confidence>,
    protected: Option<String>,
}

impl Candidate {
    pub fn new(kind: ResidueKind, category: Category, path: String, label: String) -> Candidate {
        Candidate {
            kind,
            category,
            path,
            label,
            value_name: None,
            signals: Vec::new(),
            match_text: None,
            cap: None,
            protected: None,
        }
    }

    pub fn signal(mut self, s: Signal) -> Candidate {
        self.signals.push(s);
        self
    }

    pub fn value(mut self, name: String) -> Candidate {
        self.value_name = Some(name);
        self
    }

    /// Le nom candidat comparé au programme — sert à repérer un homonyme d'une
    /// autre app installée (« AppX » vs « AppX Extended »).
    pub fn compared(mut self, text: String) -> Candidate {
        self.match_text = Some(text);
        self
    }

    /// Plafonne à Douteux quel que soit le score : données que l'utilisateur a
    /// pu créer (Documents, dossier-point) ou traces cosmétiques — jamais
    /// présélectionnées.
    pub fn at_most_doubtful(mut self) -> Candidate {
        self.cap = Some(Confidence::Douteux);
        self
    }
}

pub fn finalize(cand: Candidate, ctx: &Context, guard: &Guard) -> Option<Residue> {
    let Candidate {
        kind,
        category,
        path,
        label,
        value_name,
        mut signals,
        match_text,
        cap,
        protected: pre,
    } = cand;

    if guard.forbidden(kind, &path) {
        return None;
    }

    if let Some(text) = &match_text {
        if let Some(other) = guard.rival(text) {
            signals.push(Signal::Rival(other));
        }
    }

    let score: i32 = signals.iter().map(Signal::weight).sum();
    if score < FLOOR {
        return None;
    }

    let protected = pre.or_else(|| guard.veto(kind, &path, &label));
    let evidence = signals.iter().map(|s| s.evidence(ctx)).collect();
    Some(Residue {
        kind,
        category,
        path,
        label,
        value_name,
        confidence: tier(score, cap),
        score,
        evidence,
        protected,
    })
}

fn tier(score: i32, cap: Option<Confidence>) -> Confidence {
    let raw = if score >= TRES_SUR {
        Confidence::TresSur
    } else if score >= SUR {
        Confidence::Sur
    } else {
        Confidence::Douteux
    };
    match cap {
        Some(c) => weaker(raw, c),
        None => raw,
    }
}

fn weaker(a: Confidence, b: Confidence) -> Confidence {
    if rank(a) <= rank(b) {
        a
    } else {
        b
    }
}

fn rank(c: Confidence) -> u8 {
    match c {
        Confidence::Douteux => 0,
        Confidence::Sur => 1,
        Confidence::TresSur => 2,
    }
}

pub fn canon(path: &str) -> String {
    path.trim().to_lowercase().replace('/', "\\").trim_end_matches('\\').to_string()
}

#[cfg(test)]
mod tests {
    //! Calibration figée, sans machine : les poids, les seuils et le câblage de
    //! `finalize` (plancher, plafond, pénalité rival, veto rendu visible). Le
    //! corpus règle les valeurs ; ces tests interdisent qu'on les bouge par
    //! inadvertance. Les finders eux-mêmes lisent le disque — hors de ce palier.
    use super::*;
    use crate::inventory::{Inventory, Origin, Program, Scope};

    fn seed(name: &str, install_dir: Option<&str>) -> ScanSeed {
        ScanSeed {
            name: name.into(),
            publisher: None,
            install_dir: install_dir.map(str::to_string),
            registry_key: None,
            executables: Vec::new(),
            captured_shortcuts: Vec::new(),
        }
    }

    fn program(name: &str, install_dir: Option<&str>) -> Program {
        Program {
            id: format!("test::{name}"),
            name: name.into(),
            version: None,
            publisher: None,
            installed_on: None,
            size_bytes: None,
            origin: Origin::Exe,
            scope: Scope::Machine,
            install_dir: install_dir.map(str::to_string),
            install_dir_source: None,
            uninstall_string: None,
            quiet_uninstall_string: None,
            registry_key: Some(format!(r"HKEY_LOCAL_MACHINE\SOFTWARE\test-{name}")),
            package_full_name: None,
            orphan: false,
            icon: None,
        }
    }

    fn folder(path: &str, label: &str) -> Candidate {
        Candidate::new(ResidueKind::Folder, Category::Files, path.into(), label.into())
    }

    /// Le corpus a calé chaque poids ; on les épingle un par un pour qu'un
    /// glissement soit un test rouge, pas une régression silencieuse.
    #[test]
    fn chaque_signal_porte_son_poids() {
        assert_eq!(Signal::IsInstallDir.weight(), 120);
        assert_eq!(Signal::InsideInstallDir.weight(), 100);
        assert_eq!(Signal::EmptyInstallRoot.weight(), 80);
        assert_eq!(Signal::ValueIntoDir.weight(), 90);
        assert_eq!(Signal::ShortcutIntoDir.weight(), 90);
        assert_eq!(Signal::InSnapshot.weight(), 80);
        assert_eq!(Signal::UninstallKey.weight(), 100);
        assert_eq!(Signal::ExeName.weight(), 65);
        assert_eq!(Signal::PublisherFolder.weight(), 35);
        assert_eq!(Signal::SystemObject(String::new()).weight(), 110);
        assert_eq!(Signal::OpenWithProgid(String::new()).weight(), 90);
        assert_eq!(Signal::Rival(String::new()).weight(), -60);
        // Une association n'a aucun poids propre : sa confiance vient du nom et du
        // renvoi au dossier, jamais du seul fait d'exister sous Classes.
        assert_eq!(Signal::Association(String::new()).weight(), 0);
    }

    #[test]
    fn le_poids_du_nom_suit_le_type_de_correspondance() {
        assert_eq!(name_weight(&NameMatch::Exact), 70);
        assert_eq!(name_weight(&NameMatch::Contains), 30);
        assert_eq!(name_weight(&NameMatch::Close(1.0)), 45);
        assert_eq!(name_weight(&NameMatch::Close(0.82)), 36); // (0.82 × 45) tronqué
        assert_eq!(Signal::Name(NameMatch::Exact).weight(), 70);
        assert_eq!(Signal::PublisherName(NameMatch::Contains).weight(), 30);
    }

    /// Les frontières des paliers, aux valeurs exactes : 60 = Sûr, 100 = Très sûr.
    #[test]
    fn les_frontieres_de_palier_sont_exactes() {
        assert_eq!(tier(29, None), Confidence::Douteux);
        assert_eq!(tier(59, None), Confidence::Douteux);
        assert_eq!(tier(60, None), Confidence::Sur);
        assert_eq!(tier(99, None), Confidence::Sur);
        assert_eq!(tier(100, None), Confidence::TresSur);
        assert_eq!(tier(120, None), Confidence::TresSur);
    }

    /// Le plafond n'abaisse que : un plafond « Très sûr » ne remonte jamais un
    /// score moyen, un plafond « Douteux » écrase un score fort.
    #[test]
    fn le_plafond_ne_fait_que_baisser() {
        assert_eq!(tier(120, Some(Confidence::Douteux)), Confidence::Douteux);
        assert_eq!(tier(120, Some(Confidence::Sur)), Confidence::Sur);
        assert_eq!(tier(60, Some(Confidence::TresSur)), Confidence::Sur);
    }

    #[test]
    fn finalize_pose_score_confiance_et_preuve() {
        let seed = seed("ZzzCalib", Some(r"C:\Program Files\ZzzCalib"));
        let ctx = Context::new(&seed);
        let guard = Guard::new(&seed, &Inventory { programs: Vec::new(), warnings: Vec::new() });

        let cand = folder(r"C:\Program Files\ZzzCalib", "ZzzCalib").signal(Signal::IsInstallDir);
        let r = finalize(cand, &ctx, &guard).expect("un dossier d'installation est retenu");
        assert_eq!(r.score, 120);
        assert_eq!(r.confidence, Confidence::TresSur);
        assert!(r.protected.is_none());
        assert_eq!(r.evidence.len(), 1);
        assert!(r.evidence[0].contains("dossier d'installation"));
    }

    #[test]
    fn finalize_rejette_sous_le_plancher() {
        let seed = seed("ZzzCalib", None);
        let ctx = Context::new(&seed);
        let guard = Guard::new(&seed, &Inventory { programs: Vec::new(), warnings: Vec::new() });
        // 0.6 × 45 = 27, sous le plancher de 30 : rien ne sort.
        let cand = folder(r"C:\Program Files\Zzz\bin", "bin").signal(Signal::Name(NameMatch::Close(0.6)));
        assert!(finalize(cand, &ctx, &guard).is_none());
    }

    #[test]
    fn finalize_respecte_le_plafond() {
        let seed = seed("ZzzCalib", Some(r"C:\Users\x\Documents\ZzzCalib"));
        let ctx = Context::new(&seed);
        let guard = Guard::new(&seed, &Inventory { programs: Vec::new(), warnings: Vec::new() });
        let cand = folder(r"C:\Users\x\Documents\ZzzCalib", "ZzzCalib")
            .signal(Signal::IsInstallDir)
            .at_most_doubtful();
        let r = finalize(cand, &ctx, &guard).expect("retenu");
        assert_eq!(r.score, 120);
        assert_eq!(r.confidence, Confidence::Douteux, "plafonné malgré un score maximal");
    }

    #[test]
    fn finalize_ecarte_un_chemin_interdit_sans_le_montrer() {
        let seed = seed("ZzzCalib", None);
        let ctx = Context::new(&seed);
        let guard = Guard::new(&seed, &Inventory { programs: Vec::new(), warnings: Vec::new() });
        // Une clé conteneur partagée n'est jamais un candidat, quel que soit le score.
        let cand = Candidate::new(
            ResidueKind::RegistryKey,
            Category::Registry,
            r"HKEY_LOCAL_MACHINE\SOFTWARE\Classes".into(),
            "Classes".into(),
        )
        .signal(Signal::UninstallKey);
        assert!(finalize(cand, &ctx, &guard).is_none());
    }

    #[test]
    fn finalize_applique_la_penalite_rival() {
        let seed = seed("Foobar", Some(r"C:\Program Files\Foobar"));
        let ctx = Context::new(&seed);
        let inv = Inventory {
            programs: vec![program("Foobar Widget", Some(r"C:\Program Files\FoobarWidget"))],
            warnings: Vec::new(),
        };
        let guard = Guard::new(&seed, &inv);
        // Un dossier fort (120) mais dont le nom coïncide avec un autre programme :
        // la pénalité (−60) le ramène à Sûr, et sa preuve porte l'avertissement.
        let cand = folder(r"C:\Program Files\Foobar\shared", "Foobar Widget")
            .signal(Signal::IsInstallDir)
            .compared("Foobar Widget".into());
        let r = finalize(cand, &ctx, &guard).expect("retenu, mais pénalisé");
        assert_eq!(r.score, 60);
        assert_eq!(r.confidence, Confidence::Sur);
        assert!(r.evidence.iter().any(|e| e.contains("proche d'un autre programme installé")));
    }

    /// Un item vétôté n'est pas jeté : il ressort marqué « protégé » — le filet
    /// de sécurité rendu visible, jamais compté comme retirable.
    #[test]
    fn finalize_garde_un_item_vetote_en_protege() {
        let seed = seed("Foobar", Some(r"C:\Program Files\Foobar"));
        let ctx = Context::new(&seed);
        let guard = Guard::new(&seed, &Inventory { programs: Vec::new(), warnings: Vec::new() });
        let cand = folder(r"C:\Program Files\Foobar\vcredist", "Microsoft Visual C++ 2015 Redistributable")
            .signal(Signal::InsideInstallDir);
        let r = finalize(cand, &ctx, &guard).expect("retenu mais protégé");
        assert_eq!(r.score, 100);
        assert!(r.protected.as_deref().is_some_and(|p| p.contains("Runtime")));
    }
}
