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

/// Le point d'entrée pur, sur l'environnement réel. Les finders proposent des
/// candidats par zone blanche ; le scoring et les vetos décident. Aucune écriture.
pub fn run(seed: &ScanSeed, inventory: &Inventory) -> ScanReport {
    run_in(
        seed,
        inventory,
        &env::LiveRegistry,
        &env::LiveFileSystem,
        &system::LiveSystemObjects,
        &links::LiveShortcuts,
    )
}

/// Le moteur, providers injectés. `run` lui passe l'environnement réel ; un test
/// doré lui passe un environnement reconstitué en mémoire (registre, disque,
/// raccourcis, objets système) pour figer un rapport hors-machine, ce que la CI
/// exécute. Le `Guard` reste vif, mais sur des résidus de programmes tiers ses
/// seules lectures machine (propriété TrustedInstaller, signature) rendent un
/// verdict constant : ils ne sont jamais possédés par TrustedInstaller ni signés
/// par un autre éditeur — le rejeu reste donc déterministe.
fn run_in(
    seed: &ScanSeed,
    inventory: &Inventory,
    reg: &dyn env::Registry,
    fs: &dyn env::FileSystem,
    sys: &dyn env::SystemObjects,
    sc: &dyn env::Shortcuts,
) -> ScanReport {
    let ctx = score::Context::new(seed);
    let guard = veto::Guard::new(seed, inventory);

    let mut candidates = Vec::new();
    files::find(fs, seed, &ctx, &mut candidates);
    links::find(sc, seed, &ctx, &mut candidates);
    registry::find(reg, &ctx, &mut candidates);
    registry::find_traces(reg, &ctx, &mut candidates);
    system::find(sys, &ctx, &mut candidates);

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

    // ---- Palier doré : un instantané réel rejoué sur un environnement reconstitué. ----
    //
    // L'instantané (`…\snapshots\`) est le seed réel capturé avant désinstallation.
    // On lui adjoint l'environnement que le programme a laissé derrière lui, monté
    // en mémoire à travers les quatre joints (`env`), puis on fige le rapport que le
    // moteur en tire. Aucune machine n'est lue par les finders ; le `Guard` reste
    // vif mais inerte sur ces résidus tiers (cf. `run_in`). Déterministe, donc
    // exécuté en CI : le filet de régression de bout en bout du chantier phase 5.

    use crate::registry::{Hive, View};
    use crate::scan::env::{Fixture, FsFixture, ShortcutFixture, SystemFixture};
    use crate::uninstall::UninstallSnapshot;

    /// Une ligne stable par résidu — catégorie, type, score, confiance, chemin,
    /// éventuelle valeur, marque de protection. C'est le rapport figé : l'horodatage
    /// (dynamique) en est exclu, et l'ordre est celui, déterministe, de `sort`.
    fn render(report: &ScanReport) -> Vec<String> {
        report
            .residues
            .iter()
            .map(|r| {
                let value = r.value_name.as_deref().map(|v| format!("  [{v}]")).unwrap_or_default();
                let flag = if r.protected.is_some() { "  PROTÉGÉ" } else { "" };
                format!("{:?}/{:?} {} {:?} {}{value}{flag}", r.category, r.kind, r.score, r.confidence, r.path)
            })
            .collect()
    }

    fn seed_from_json(json: &str) -> ScanSeed {
        let snapshot: UninstallSnapshot = serde_json::from_str(json).expect("instantané valide");
        ScanSeed::from_snapshot(&snapshot)
    }

    fn replay(seed: &ScanSeed, reg: &Fixture, fs: &FsFixture, sc: &ShortcutFixture) -> Vec<String> {
        let inventory = Inventory { programs: Vec::new(), warnings: Vec::new() };
        let sys = SystemFixture::new();
        render(&run_in(seed, &inventory, reg, fs, &sys, sc))
    }

    const MUICACHE: &str =
        r"SOFTWARE\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache";

    /// Instantané réel de VLC (NSIS, VideoLAN) capturé le 2026-07-13. Rejoué sur son
    /// environnement — dossier d'installation en place, entrée Uninstall orpheline,
    /// App Paths dans les deux vues WOW, sept raccourcis pointant tous dans le dossier
    /// (trois paliers de nom), deux traces MuiCache. Le flux instantané ajoute le
    /// signal « déjà relevé » (80) à chaque raccourci capturé — d'où des scores plus
    /// hauts qu'un simple aperçu.
    #[test]
    fn instantane_vlc_fige_en_rapport() {
        let seed = seed_from_json(VLC_SNAPSHOT);
        let cu = Hive::CurrentUser;
        let lm = Hive::LocalMachine;

        let reg = Fixture::new()
            .key(lm, View::Force64, r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\VLC media player")
            .key(lm, View::Force64, r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\vlc.exe")
            .key(lm, View::Force32, r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\vlc.exe")
            .value(cu, View::Default, MUICACHE, r"C:\program files (x86)\videolan\vlc\vlc.exe.ApplicationCompany", "VideoLAN")
            .value(cu, View::Default, MUICACHE, r"C:\program files (x86)\videolan\vlc\vlc.exe.FriendlyAppName", "VLC media player");

        let fs = FsFixture::new().dir(r"C:\Program Files (x86)\VideoLAN\VLC");

        let sc = ShortcutFixture::new()
            .link(r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\VideoLAN\Documentation.lnk", r"C:\Program Files (x86)\VideoLAN\VLC\Documentation.url")
            .link(r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\VideoLAN\Release Notes.lnk", r"C:\Program Files (x86)\VideoLAN\VLC\NEWS.txt")
            .link(r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\VideoLAN\VideoLAN Website.lnk", r"C:\Program Files (x86)\VideoLAN\VLC\VideoLAN Website.url")
            .link(r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\VideoLAN\VLC media player - reset preferences and cache files.lnk", r"C:\Program Files (x86)\VideoLAN\VLC\vlc.exe")
            .link(r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\VideoLAN\VLC media player skinned.lnk", r"C:\Program Files (x86)\VideoLAN\VLC\vlc.exe")
            .link(r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\VideoLAN\VLC media player.lnk", r"C:\Program Files (x86)\VideoLAN\VLC\vlc.exe")
            .link(r"C:\Users\Public\Desktop\VLC media player.lnk", r"C:\Program Files (x86)\VideoLAN\VLC\vlc.exe");

        let expected = [
            r"Files/Folder 120 TresSur C:\Program Files (x86)\VideoLAN\VLC",
            r"Registry/RegistryKey 100 TresSur HKEY_LOCAL_MACHINE\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\VLC media player",
            r"Registry/RegistryKey 65 Sur HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\vlc.exe",
            r"Registry/RegistryKey 65 Sur HKEY_LOCAL_MACHINE\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\App Paths\vlc.exe",
            r"Shortcuts/Shortcut 240 TresSur C:\ProgramData\Microsoft\Windows\Start Menu\Programs\VideoLAN\VLC media player.lnk",
            r"Shortcuts/Shortcut 240 TresSur C:\Users\Public\Desktop\VLC media player.lnk",
            r"Shortcuts/Shortcut 200 TresSur C:\ProgramData\Microsoft\Windows\Start Menu\Programs\VideoLAN\VLC media player - reset preferences and cache files.lnk",
            r"Shortcuts/Shortcut 200 TresSur C:\ProgramData\Microsoft\Windows\Start Menu\Programs\VideoLAN\VLC media player skinned.lnk",
            r"Shortcuts/Shortcut 170 TresSur C:\ProgramData\Microsoft\Windows\Start Menu\Programs\VideoLAN\Documentation.lnk",
            r"Shortcuts/Shortcut 170 TresSur C:\ProgramData\Microsoft\Windows\Start Menu\Programs\VideoLAN\Release Notes.lnk",
            r"Shortcuts/Shortcut 170 TresSur C:\ProgramData\Microsoft\Windows\Start Menu\Programs\VideoLAN\VideoLAN Website.lnk",
            r"Traces/RegistryValue 65 Douteux HKEY_CURRENT_USER\SOFTWARE\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache  [C:\program files (x86)\videolan\vlc\vlc.exe.ApplicationCompany]",
            r"Traces/RegistryValue 65 Douteux HKEY_CURRENT_USER\SOFTWARE\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache  [C:\program files (x86)\videolan\vlc\vlc.exe.FriendlyAppName]",
        ];
        assert_eq!(replay(&seed, &reg, &fs, &sc).join("\n"), expected.join("\n"));
    }

    /// Instantané réel de HiToolsDelivery (Hikvision) capturé le 2026-07-13, rejoué
    /// **après** désinstallation : le dossier d'installation `…\client` a disparu, ne
    /// laissant que la coquille d'éditeur vide `C:\Program Files\HiToolsDelivery`, le
    /// dossier de config `%APPDATA%\hitoolsdelivery`, le protocole URL orphelin
    /// `hitools-delivery://` (dont la commande renvoie dans l'ex-dossier) et deux
    /// traces MuiCache. Couvre les manques comblés par le corpus réel (associations,
    /// coquille vide) sur un vrai seed.
    #[test]
    fn instantane_hitoolsdelivery_fige_en_rapport() {
        let seed = seed_from_json(HITOOLS_SNAPSHOT);
        let cu = Hive::CurrentUser;
        let cmd = r#""C:\Program Files\HiToolsDelivery\client\HiToolsDelivery.exe" "%1""#;

        let reg = Fixture::new()
            .value(cu, View::Default, r"Software\Classes\hitools-delivery", "URL Protocol", "")
            .value(cu, View::Default, r"Software\Classes\hitools-delivery\shell\open\command", "", cmd)
            .value(cu, View::Default, MUICACHE, r"C:\Program Files\HiToolsDelivery\client\HiToolsDelivery.exe.ApplicationCompany", "Hikvision")
            .value(cu, View::Default, MUICACHE, r"C:\Program Files\HiToolsDelivery\client\HiToolsDelivery.exe.FriendlyAppName", "HiToolsDelivery");

        // Post-désinstallation : `…\client` retiré, sa coquille d'éditeur et le
        // dossier de config restent.
        let fs = FsFixture::new()
            .var("ProgramFiles", r"C:\Program Files")
            .var("APPDATA", r"C:\Users\linel\AppData\Roaming")
            .dir(r"C:\Program Files\HiToolsDelivery")
            .dir(r"C:\Users\linel\AppData\Roaming\hitoolsdelivery");

        let sc = ShortcutFixture::new();

        let expected = [
            r"Files/Folder 150 TresSur C:\Program Files\HiToolsDelivery",
            r"Files/Folder 70 Sur C:\Users\linel\AppData\Roaming\hitoolsdelivery",
            r"Registry/RegistryKey 160 TresSur HKEY_CURRENT_USER\SOFTWARE\Classes\hitools-delivery",
            r"Traces/RegistryValue 65 Douteux HKEY_CURRENT_USER\SOFTWARE\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache  [C:\Program Files\HiToolsDelivery\client\HiToolsDelivery.exe.ApplicationCompany]",
            r"Traces/RegistryValue 65 Douteux HKEY_CURRENT_USER\SOFTWARE\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache  [C:\Program Files\HiToolsDelivery\client\HiToolsDelivery.exe.FriendlyAppName]",
        ];
        assert_eq!(replay(&seed, &reg, &fs, &sc).join("\n"), expected.join("\n"));
    }

    const VLC_SNAPSHOT: &str = r#"{
      "name": "VLC media player",
      "flatName": "vlcmediaplayer",
      "publisher": "VideoLAN",
      "version": "3.0.23",
      "origin": "exe",
      "scope": "machine",
      "installDir": "C:\\Program Files (x86)\\VideoLAN\\VLC",
      "sizeBytes": null,
      "installedOn": null,
      "registryKey": "HKEY_LOCAL_MACHINE\\SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\VLC media player",
      "productCode": null,
      "packageFullName": null,
      "executables": [
        "C:\\Program Files (x86)\\VideoLAN\\VLC\\uninstall.exe",
        "C:\\Program Files (x86)\\VideoLAN\\VLC\\vlc-cache-gen.exe",
        "C:\\Program Files (x86)\\VideoLAN\\VLC\\vlc.exe"
      ],
      "shortcuts": [
        { "lnk": "C:\\ProgramData\\Microsoft\\Windows\\Start Menu\\Programs\\VideoLAN\\Documentation.lnk", "target": "C:\\Program Files (x86)\\VideoLAN\\VLC\\Documentation.url" },
        { "lnk": "C:\\ProgramData\\Microsoft\\Windows\\Start Menu\\Programs\\VideoLAN\\Release Notes.lnk", "target": "C:\\Program Files (x86)\\VideoLAN\\VLC\\NEWS.txt" },
        { "lnk": "C:\\ProgramData\\Microsoft\\Windows\\Start Menu\\Programs\\VideoLAN\\VideoLAN Website.lnk", "target": "C:\\Program Files (x86)\\VideoLAN\\VLC\\VideoLAN Website.url" },
        { "lnk": "C:\\ProgramData\\Microsoft\\Windows\\Start Menu\\Programs\\VideoLAN\\VLC media player - reset preferences and cache files.lnk", "target": "C:\\Program Files (x86)\\VideoLAN\\VLC\\vlc.exe" },
        { "lnk": "C:\\ProgramData\\Microsoft\\Windows\\Start Menu\\Programs\\VideoLAN\\VLC media player skinned.lnk", "target": "C:\\Program Files (x86)\\VideoLAN\\VLC\\vlc.exe" },
        { "lnk": "C:\\ProgramData\\Microsoft\\Windows\\Start Menu\\Programs\\VideoLAN\\VLC media player.lnk", "target": "C:\\Program Files (x86)\\VideoLAN\\VLC\\vlc.exe" },
        { "lnk": "C:\\Users\\Public\\Desktop\\VLC media player.lnk", "target": "C:\\Program Files (x86)\\VideoLAN\\VLC\\vlc.exe" }
      ],
      "capturedAt": "2026-07-13T02:19:36"
    }"#;

    const HITOOLS_SNAPSHOT: &str = r#"{
      "name": "HiToolsDelivery",
      "flatName": "hitoolsdelivery",
      "publisher": "Hangzhou Hikvision Digital Technology Co., Ltd.",
      "version": "2.1.0.6",
      "origin": "exe",
      "scope": "machine",
      "installDir": "C:\\Program Files\\HiToolsDelivery\\client",
      "sizeBytes": null,
      "installedOn": null,
      "registryKey": "HKEY_LOCAL_MACHINE\\SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\HiToolsDelivery",
      "productCode": null,
      "packageFullName": null,
      "executables": [
        "C:\\Program Files\\HiToolsDelivery\\client\\HiToolsDelivery.exe",
        "C:\\Program Files\\HiToolsDelivery\\client\\ParamCalibrate.exe",
        "C:\\Program Files\\HiToolsDelivery\\client\\openssl.exe",
        "C:\\Program Files\\HiToolsDelivery\\client\\uninst.exe"
      ],
      "shortcuts": [
        { "lnk": "C:\\Users\\linel\\AppData\\Roaming\\Microsoft\\Windows\\Start Menu\\Programs\\HiToolsDelivery\\HiToolsDelivery.lnk", "target": "C:\\Program Files\\HiToolsDelivery\\client\\HiToolsDelivery.exe" },
        { "lnk": "C:\\ProgramData\\Microsoft\\Windows\\Start Menu\\Programs\\HiToolsDelivery\\HiToolsDelivery.lnk", "target": "C:\\Program Files\\HiToolsDelivery\\client\\HiToolsDelivery.exe" }
      ],
      "capturedAt": "2026-07-13T02:31:51"
    }"#;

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
