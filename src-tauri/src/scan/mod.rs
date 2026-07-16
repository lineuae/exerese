//! Le moteur de scan, en dry-run par construction : un seed entre, un rapport
//! sort, `run` n'écrit rien. Seul `persist` touche au disque, et il n'écrit
//! qu'un rapport — jamais une suppression. La phase 5 consommera un rapport
//! revu ; l'inverse n'existe pas.

mod env;
mod files;
mod links;
mod name;
mod registry;
mod score;
mod signature;
mod system;
mod veto;

pub use veto::Guard;

use serde::{Deserialize, Serialize};

use crate::inventory::Inventory;
use crate::uninstall::{UninstallRequest, UninstallSnapshot};

/// L'identité de ce qu'on cherche : ce que l'instantané a retenu avant que la
/// clé ne meure, ou ce qu'un programme encore installé donne (aperçu / harnais).
pub struct ScanSeed {
    pub name: String,
    pub publisher: Option<String>,
    pub install_dir: Option<String>,
    pub registry_key: Option<String>,
    pub executables: Vec<String>,
    /// Chemins des .lnk relevés avant désinstallation, en minuscules : un
    /// raccourci resté là qui figurait déjà dans l'instantané est un signal fort.
    pub captured_shortcuts: Vec<String>,
}

impl ScanSeed {
    pub fn from_snapshot(s: &UninstallSnapshot) -> ScanSeed {
        ScanSeed {
            name: s.name.clone(),
            publisher: s.publisher.clone(),
            install_dir: s.install_dir.clone(),
            registry_key: s.registry_key.clone(),
            executables: s.executables.clone(),
            captured_shortcuts: s.shortcuts.iter().map(|f| f.lnk.to_lowercase()).collect(),
        }
    }

    /// Seed d'un programme encore installé — l'aperçu avant désinstallation et
    /// le harnais de dev. Ses exécutables sont photographiés superficiellement,
    /// comme le fait l'instantané de la phase 2.
    pub fn from_request(req: &UninstallRequest) -> ScanSeed {
        ScanSeed {
            name: req.name.clone(),
            publisher: req.publisher.clone(),
            install_dir: req.install_dir.clone(),
            registry_key: req.registry_key.clone(),
            executables: root_executables(req.install_dir.as_deref()),
            captured_shortcuts: Vec::new(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanReport {
    pub target: Target,
    pub residues: Vec<Residue>,
    pub scanned_at: String,
    pub notes: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    pub name: String,
    pub publisher: Option<String>,
    pub install_dir: Option<String>,
    /// Portée à la phase 5 : rebâtir un seed fidèle pour repasser les vetos.
    pub registry_key: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Residue {
    pub kind: ResidueKind,
    pub category: Category,
    /// Chemin de fichier ou clé complète (`HKEY_…\…`) — ce dont la phase 5 a
    /// besoin pour agir, et la phase 4 pour ouvrir dans l'Explorateur/regedit.
    pub path: String,
    pub label: String,
    pub value_name: Option<String>,
    pub confidence: Confidence,
    pub score: i32,
    pub evidence: Vec<String>,
    /// `Some(raison)` si un veto a joué : gardé au rapport comme preuve que le
    /// filet fonctionne, jamais compté comme retirable.
    pub protected: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum ResidueKind {
    Folder,
    File,
    Shortcut,
    RegistryKey,
    RegistryValue,
    Service,
    ScheduledTask,
    FirewallRule,
}

impl ResidueKind {
    /// Un objet système : ni fichier ni clé, retiré via son API propre (SCM,
    /// planificateur, pare-feu), sans corbeille et hors présélection.
    pub fn is_system(self) -> bool {
        matches!(self, ResidueKind::Service | ResidueKind::ScheduledTask | ResidueKind::FirewallRule)
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Category {
    Files,
    Registry,
    Startup,
    Shortcuts,
    Traces,
    System,
}

#[derive(Serialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum Confidence {
    TresSur,
    Sur,
    Douteux,
}

/// Le point d'entrée pur. Les finders proposent des candidats par zone
/// blanche ; le scoring et les vetos décident. Aucune écriture.
pub fn run(seed: &ScanSeed, inventory: &Inventory) -> ScanReport {
    let ctx = score::Context::new(seed);
    let guard = veto::Guard::new(seed, inventory);

    let reg = env::LiveRegistry;
    let fs = env::LiveFileSystem;
    let sys = system::LiveSystemObjects;
    let mut candidates = Vec::new();
    files::find(&fs, seed, &ctx, &mut candidates);
    links::find(seed, &ctx, &mut candidates);
    registry::find(&reg, &ctx, &mut candidates);
    registry::find_traces(&reg, &ctx, &mut candidates);
    system::find(&sys, &ctx, &mut candidates);

    let mut residues: Vec<Residue> =
        candidates.into_iter().filter_map(|c| score::finalize(c, &ctx, &guard)).collect();
    dedup(&mut residues);
    sort(&mut residues);

    let (scanned_at, _) = crate::appdata::local_now();
    ScanReport {
        target: Target {
            name: seed.name.clone(),
            publisher: seed.publisher.clone(),
            install_dir: seed.install_dir.clone(),
            registry_key: seed.registry_key.clone(),
        },
        residues,
        scanned_at,
        notes: build_notes(seed),
    }
}

fn build_notes(seed: &ScanSeed) -> Vec<String> {
    let mut notes = Vec::new();
    if seed.install_dir.is_none() {
        notes.push(
            "Dossier d'installation inconnu : recherche limitée au nom, à l'éditeur et au registre."
                .to_string(),
        );
    }
    notes
}

pub fn persist(report: &ScanReport) -> Result<String, String> {
    let dir = crate::appdata::dir("reports")?;
    let (_, compact) = crate::appdata::local_now();
    let file = dir.join(format!("{compact}-{}.json", crate::appdata::slug(&report.target.name)));
    let json = serde_json::to_vec_pretty(report).map_err(|e| e.to_string())?;
    std::fs::write(&file, json).map_err(|e| e.to_string())?;
    Ok(file.to_string_lossy().to_string())
}

/// Deux finders peuvent tomber sur le même artefact (un raccourci vers le
/// dossier, une clé et sa valeur) : on garde la meilleure preuve.
fn dedup(residues: &mut Vec<Residue>) {
    residues.sort_by(|a, b| identity(a).cmp(&identity(b)).then(b.score.cmp(&a.score)));
    residues.dedup_by(|a, b| identity(a) == identity(b));
}

fn identity(r: &Residue) -> (String, String) {
    (r.path.to_lowercase(), r.value_name.clone().unwrap_or_default().to_lowercase())
}

fn sort(residues: &mut [Residue]) {
    use std::cmp::Reverse;
    residues.sort_by(|a, b| {
        let key = |r: &Residue| {
            (r.protected.is_some(), cat_order(r.category), Reverse(r.score), r.path.to_lowercase())
        };
        key(a).cmp(&key(b))
    });
}

fn cat_order(c: Category) -> u8 {
    match c {
        Category::Files => 0,
        Category::Registry => 1,
        Category::Startup => 2,
        Category::Shortcuts => 3,
        Category::System => 4,
        Category::Traces => 5,
    }
}

/// Exécutables à la racine du dossier — l'équivalent superficiel de ce que
/// l'instantané capture, pour amorcer un seed depuis un programme installé.
fn root_executables(dir: Option<&str>) -> Vec<String> {
    let Some(dir) = dir else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<String> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) && p.is_file())
        .map(|p| p.to_string_lossy().to_string())
        .collect();
    found.sort();
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::Origin;
    use crate::uninstall::UninstallRequest;

    /// Le harnais de la phase 3 : scanner une app encore installée sans la
    /// désinstaller. Le rapport doit au minimum retrouver son dossier
    /// d'installation, et rien de vétôté ne doit être compté retirable. Imprime
    /// le rapport pour calibrer les signaux (cargo test -- --nocapture).
    #[test]
    #[ignore = "harnais d'inspection : dépend des logiciels installés — cargo test -- --ignored"]
    fn harnais_scan_app_installee() {
        let _serial = crate::testlock::serial();
        let inventory = crate::inventory::collect().expect("inventaire");
        let target = inventory
            .programs
            .iter()
            .find(|p| p.origin != Origin::Store && !p.orphan && p.install_dir.is_some());
        let Some(program) = target else {
            println!("aucune app classique résolue à scanner");
            return;
        };

        let req = UninstallRequest {
            name: program.name.clone(),
            publisher: program.publisher.clone(),
            version: program.version.clone(),
            origin: program.origin,
            scope: program.scope,
            install_dir: program.install_dir.clone(),
            size_bytes: program.size_bytes,
            installed_on: program.installed_on.clone(),
            registry_key: program.registry_key.clone(),
            uninstall_string: program.uninstall_string.clone(),
            quiet_uninstall_string: program.quiet_uninstall_string.clone(),
            package_full_name: program.package_full_name.clone(),
            orphan: program.orphan,
        };
        let seed = ScanSeed::from_request(&req);
        let report = run(&seed, &inventory);
        print_report(&report);

        let dir = program.install_dir.clone().unwrap();
        assert!(
            report.residues.iter().any(|r| r.path.eq_ignore_ascii_case(&dir)),
            "le dossier d'installation doit être retrouvé"
        );
        let json = serde_json::to_string(&report).expect("sérialisation IPC");
        assert!(json.contains("\"residues\"") && json.contains("\"confidence\""));
    }

    /// Un dossier système au hasard hors zones blanches ne doit jamais devenir
    /// un candidat : la liste blanche est un point de départ, pas un filtre.
    #[test]
    fn windows_hors_perimetre() {
        let _serial = crate::testlock::serial();
        let inventory = crate::inventory::collect().expect("inventaire");
        let seed = ScanSeed {
            name: "Windows".to_string(),
            publisher: Some("Microsoft Corporation".to_string()),
            install_dir: Some(r"C:\Windows".to_string()),
            registry_key: None,
            executables: Vec::new(),
            captured_shortcuts: Vec::new(),
        };
        let report = run(&seed, &inventory);
        assert!(
            report.residues.iter().all(|r| !r.path.to_lowercase().starts_with(r"c:\windows")),
            "aucun chemin sous C:\\Windows ne doit apparaître"
        );
    }

    /// Mesure de la passe finale : temps de l'inventaire, puis du scan sur chaque
    /// app résolue du parc réel (pire cas relevé). Machine-dépendant et destiné au
    /// build release :
    /// `cargo test --release perf_inventaire_et_scan -- --ignored --nocapture`.
    /// Cibles : inventaire ~1 s, scan ~10 s par app.
    #[test]
    #[ignore = "mesure de perf, machine-dépendante — à lancer à la main en release"]
    fn perf_inventaire_et_scan() {
        use std::time::Instant;
        let _serial = crate::testlock::serial();

        let t = Instant::now();
        let inventory = crate::inventory::collect().expect("inventaire");
        let inv_ms = t.elapsed().as_millis();
        println!("inventaire : {} programmes en {inv_ms} ms", inventory.programs.len());

        let scannables: Vec<_> = inventory
            .programs
            .iter()
            .filter(|p| p.origin != Origin::Store && !p.orphan && p.install_dir.is_some())
            .collect();

        let (mut total, mut worst, mut worst_label) = (0u128, 0u128, String::new());
        for program in &scannables {
            let seed = seed_for(program);
            let t = Instant::now();
            let report = run(&seed, &inventory);
            let ms = t.elapsed().as_millis();
            total += ms;
            if ms >= worst {
                worst = ms;
                worst_label = format!("{} — {} résidus", program.name, report.residues.len());
            }
        }
        let n = scannables.len().max(1) as u128;
        println!(
            "scan : {} apps, moyenne {} ms, pire {worst} ms ({worst_label})",
            scannables.len(),
            total / n
        );
    }

    fn seed_for(p: &crate::inventory::Program) -> ScanSeed {
        ScanSeed::from_request(&UninstallRequest {
            name: p.name.clone(),
            publisher: p.publisher.clone(),
            version: p.version.clone(),
            origin: p.origin,
            scope: p.scope,
            install_dir: p.install_dir.clone(),
            size_bytes: p.size_bytes,
            installed_on: p.installed_on.clone(),
            registry_key: p.registry_key.clone(),
            uninstall_string: p.uninstall_string.clone(),
            quiet_uninstall_string: p.quiet_uninstall_string.clone(),
            package_full_name: p.package_full_name.clone(),
            orphan: p.orphan,
        })
    }

    fn print_report(report: &ScanReport) {
        println!("=== scan « {} » — {} résidus ===", report.target.name, report.residues.len());
        for note in &report.notes {
            println!("note : {note}");
        }
        for r in &report.residues {
            let tag = match r.confidence {
                Confidence::TresSur => "TRÈS SÛR",
                Confidence::Sur => "SÛR",
                Confidence::Douteux => "DOUTEUX",
            };
            let flag = r.protected.as_deref().map(|p| format!("  [PROTÉGÉ : {p}]")).unwrap_or_default();
            println!("[{tag}] {:?}/{:?} {} — {}{flag}", r.category, r.kind, r.score, r.path);
            for e in &r.evidence {
                println!("      · {e}");
            }
        }
    }
}
