//! La phase 5 : le retrait, réversible par construction. Un rapport revu entre
//! (les items que l'utilisateur a cochés), une opération journalisée sort. Rien
//! n'est supprimé définitivement : fichiers à la corbeille, clés exportées en
//! .reg avant d'être retirées, tout consigné pour l'annulation.
//!
//! L'ordre est immuable : pré-vol (repasser existence + vetos sur un inventaire
//! frais) → sauvegarde → retrait → journal. La sauvegarde précède toujours la
//! suppression ; un item dont la sauvegarde échoue n'est jamais retiré.

mod elevate;
mod files;
mod journal;
mod preflight;
mod registry;
mod restore_point;
mod system;

use std::collections::BTreeSet;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::scan::{Category, Guard, ResidueKind, ScanSeed};
use preflight::Verdict;
use restore_point::RestorePoint;

pub use elevate::ELEVATED_OP_FLAG;

/// L'identité du programme visé, telle que le rapport de scan la porte —
/// suffisante pour rebâtir la garde du scan au pré-vol.
#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RemovalTarget {
    pub name: String,
    pub publisher: Option<String>,
    pub install_dir: Option<String>,
    pub registry_key: Option<String>,
}

/// Un résidu que l'utilisateur a retenu au retrait — le sous-ensemble d'un
/// `Residue` dont l'action a besoin.
#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RemovalItem {
    pub kind: ResidueKind,
    pub category: Category,
    pub path: String,
    pub label: String,
    pub value_name: Option<String>,
}

impl RemovalItem {
    /// Reconstruit l'item d'action depuis son issue journalisée — ce dont la
    /// reprise élevée a besoin pour rejouer un retrait resté en attente.
    fn from_outcome(o: &ItemOutcome) -> RemovalItem {
        RemovalItem {
            kind: o.kind,
            category: o.category,
            path: o.path.clone(),
            label: o.label.clone(),
            value_name: o.value_name.clone(),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemovalRequest {
    pub target: RemovalTarget,
    pub items: Vec<RemovalItem>,
    #[serde(default)]
    pub restore_point: bool,
}

/// Le sort d'un item, tel qu'il part au journal et remonte à la revue.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(tag = "state", content = "reason", rename_all = "camelCase")]
pub enum ItemStatus {
    /// Fichier / dossier / raccourci envoyé à la corbeille.
    Recycled,
    /// Clé ou valeur supprimée, après export .reg.
    Removed,
    /// Déjà absent au pré-vol.
    Skipped(String),
    /// Refusé au pré-vol par un veto.
    Refused(String),
    /// Droits administrateur requis (zone machine).
    NeedsElevation,
    /// Autre échec (fichier verrouillé…).
    Failed(String),
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ItemOutcome {
    pub kind: ResidueKind,
    pub category: Category,
    pub path: String,
    pub label: String,
    pub value_name: Option<String>,
    pub status: ItemStatus,
    /// Fichier .reg de sauvegarde dans le dossier d'opération (clés/valeurs).
    pub backup: Option<String>,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct OperationRecord {
    pub id: String,
    pub target: RemovalTarget,
    pub started_at: String,
    pub restore_point: String,
    pub items: Vec<ItemOutcome>,
    pub undone_at: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UndoOutcome {
    pub registry_restored: usize,
    pub registry_failed: usize,
    pub files_in_recycle_bin: usize,
    /// Objets système retirés : non recréés (définition conservée au journal).
    pub system_removed: usize,
    pub note: String,
}

/// L'échec d'une opération de bas niveau, avec le seul discriminant qui change
/// la suite : un refus d'accès devient « droits requis », le reste un échec net.
pub struct OpError {
    access_denied: bool,
    message: String,
}

impl OpError {
    fn denied() -> OpError {
        OpError { access_denied: true, message: "Droits administrateur requis.".into() }
    }
    fn other(message: String) -> OpError {
        OpError { access_denied: false, message }
    }
}

impl From<windows::core::Error> for OpError {
    fn from(e: windows::core::Error) -> OpError {
        const E_ACCESSDENIED: u32 = 0x8007_0005;
        const E_SHARING: u32 = 0x8007_0020;
        match e.code().0 as u32 {
            E_ACCESSDENIED => OpError::denied(),
            E_SHARING => OpError::other("Fichier ouvert par un programme — fermez-le puis réessayez.".into()),
            code => OpError::other(format!("Échec ({code:#010x}).")),
        }
    }
}

/// Exécute le retrait d'une sélection revue, du pré-vol au journal.
pub fn perform(req: RemovalRequest) -> Result<OperationRecord, String> {
    let inventory = crate::inventory::collect()?;
    let guard = Guard::new(&seed_from(&req.target), &inventory);

    let (started_at, compact) = crate::appdata::local_now();
    let id = format!("{compact}-{}", crate::appdata::slug(&req.target.name));
    let op_dir = crate::appdata::dir("operations")?.join(&id);
    std::fs::create_dir_all(&op_dir).map_err(|e| e.to_string())?;

    let rp = if req.restore_point {
        restore_point::begin(&format!("exérèse — {}", req.target.name))
    } else {
        RestorePoint::Skipped("non demandé".into())
    };
    let restore_note = match &rp {
        RestorePoint::Created(_) => "créé".to_string(),
        RestorePoint::Skipped(reason) => reason.clone(),
    };

    let recycler = files::Recycler::new();
    let mut items: Vec<ItemOutcome> = Vec::with_capacity(req.items.len());
    for (i, item) in req.items.iter().enumerate() {
        let (status, backup) = match preflight::check(item, &guard) {
            Verdict::Skip(reason) => (ItemStatus::Skipped(reason), None),
            Verdict::Refuse(reason) => (ItemStatus::Refused(reason), None),
            Verdict::Clear => act(item, i, &op_dir, &recycler),
        };
        items.push(outcome(item, status, backup));
    }
    let empties = sweep_empty_parents_collect(&items, &guard, &recycler);
    items.extend(empties);
    let reg_empties = sweep_empty_registry_parents(&items, &guard, &op_dir, items.len());
    items.extend(reg_empties);

    if let RestorePoint::Created(sequence) = rp {
        restore_point::end(sequence);
    }

    let record = OperationRecord {
        id,
        target: req.target,
        started_at,
        restore_point: restore_note,
        items,
        undone_at: None,
    };
    journal::write(&op_dir, &record)?;
    Ok(record)
}

/// Annule un nettoyage : réimport des .reg (le registre revient exactement),
/// et — la corbeille ne se restaure pas de façon fiable par programme — un
/// décompte honnête des fichiers à ressortir soi-même de la corbeille.
pub fn undo(operation_id: String) -> Result<UndoOutcome, String> {
    let op_dir = crate::appdata::dir("operations")?.join(&operation_id);
    let mut record = journal::read(&op_dir).ok_or_else(|| "Opération introuvable.".to_string())?;
    if record.undone_at.is_some() {
        return Err("Ce nettoyage a déjà été annulé.".into());
    }

    let mut registry_restored = 0;
    let mut registry_failed = 0;
    let mut files_in_recycle_bin = 0;
    let mut system_removed = 0;
    for item in &record.items {
        match item.status {
            // Un objet système « retiré » a sa définition au journal, jamais un
            // .reg : on ne le réimporte pas, on le signale simplement.
            ItemStatus::Removed if item.kind.is_system() => system_removed += 1,
            ItemStatus::Removed => {
                let restored = item
                    .backup
                    .as_ref()
                    .is_some_and(|b| registry::import(&op_dir.join(b)).is_ok());
                if restored {
                    registry_restored += 1;
                } else {
                    registry_failed += 1;
                }
            }
            ItemStatus::Recycled => files_in_recycle_bin += 1,
            _ => {}
        }
    }

    let (undone_at, _) = crate::appdata::local_now();
    record.undone_at = Some(undone_at);
    journal::write(&op_dir, &record)?;

    Ok(UndoOutcome {
        registry_restored,
        registry_failed,
        files_in_recycle_bin,
        system_removed,
        note: undo_note(registry_restored, registry_failed, files_in_recycle_bin, system_removed),
    })
}

pub fn history() -> Result<Vec<OperationRecord>, String> {
    journal::list()
}

/// Côté GUI : reprend en administrateur les items d'une opération restés en zone
/// machine. Relance élevée avec reprise (branche `--elevated-op`, hors instance
/// unique), attente, puis relecture du journal réécrit. Refuse tôt s'il n'y a
/// rien à élever — inutile de déclencher l'UAC pour rien.
pub fn elevate_operation(operation_id: String) -> Result<OperationRecord, String> {
    let op_dir = crate::appdata::dir("operations")?.join(&operation_id);
    let record = journal::read(&op_dir).ok_or_else(|| "Opération introuvable.".to_string())?;
    if record.undone_at.is_some() {
        return Err("Ce nettoyage a été annulé — plus rien à reprendre.".into());
    }
    if !record.items.iter().any(|i| i.status == ItemStatus::NeedsElevation) {
        return Err("Aucun élément n'attend les droits administrateur.".into());
    }
    elevate::relaunch_and_wait(&op_dir)?;
    journal::read(&op_dir).ok_or_else(|| "Journal illisible après l'élévation.".to_string())
}

/// Côté élevé (headless) : rejoue les items en attente et réécrit le journal.
/// Appelé par la branche `--elevated-op` de `run`, avec le dossier d'opération en
/// absolu (il peut relever d'un autre profil si l'UAC a élevé vers un compte
/// administrateur distinct).
pub fn replay_from_dir(op_dir: &Path) -> Result<OperationRecord, String> {
    elevate::replay(op_dir)
}

fn act(
    item: &RemovalItem,
    index: usize,
    op_dir: &Path,
    recycler: &files::Recycler,
) -> (ItemStatus, Option<String>) {
    match item.kind {
        ResidueKind::RegistryKey => remove_key(item, index, op_dir),
        ResidueKind::RegistryValue => remove_value(item, index, op_dir),
        ResidueKind::Folder | ResidueKind::File | ResidueKind::Shortcut => {
            match recycler.recycle(&item.path) {
                Ok(()) => (ItemStatus::Recycled, None),
                Err(e) => (status_from(e), None),
            }
        }
        ResidueKind::Service | ResidueKind::ScheduledTask | ResidueKind::FirewallRule => {
            system::remove(item, index, op_dir)
        }
    }
}

fn remove_key(item: &RemovalItem, index: usize, op_dir: &Path) -> (ItemStatus, Option<String>) {
    let filename = format!("{index:02}-{}.reg", crate::appdata::slug(&item.label));
    if let Err(e) = registry::export_key(&item.path, &op_dir.join(&filename)) {
        return (status_from(e), None);
    }
    match registry::delete_key(&item.path) {
        Ok(()) => (ItemStatus::Removed, Some(filename)),
        Err(e) => (status_from(e), Some(filename)),
    }
}

fn remove_value(item: &RemovalItem, index: usize, op_dir: &Path) -> (ItemStatus, Option<String>) {
    let Some(value_name) = &item.value_name else {
        return (ItemStatus::Failed("Valeur sans nom.".into()), None);
    };
    let filename = format!("{index:02}-{}.reg", crate::appdata::slug(&item.label));
    if let Err(e) = registry::backup_value(&item.path, value_name, &op_dir.join(&filename)) {
        return (status_from(e), None);
    }
    match registry::delete_value(&item.path, value_name) {
        Ok(()) => (ItemStatus::Removed, Some(filename)),
        Err(e) => (status_from(e), Some(filename)),
    }
}

fn status_from(err: OpError) -> ItemStatus {
    if err.access_denied {
        ItemStatus::NeedsElevation
    } else {
        ItemStatus::Failed(err.message)
    }
}

/// La passe finale : un dossier d'éditeur (`…\Adobe`) ou de menu Démarrer devenu
/// vide après le retrait de son contenu part à son tour — mais seulement s'il est
/// réellement vide et jamais une racine de zone (la garde le refuse).
fn sweep_empty_parents_collect(
    items: &[ItemOutcome],
    guard: &Guard,
    recycler: &files::Recycler,
) -> Vec<ItemOutcome> {
    // On part des parents de tout ce qui a été recyclé (dossiers, fichiers,
    // raccourcis), puis on **remonte** : retirer un sous-dossier peut vider son
    // parent, qui peut à son tour vider le sien (`…\VideoLAN\VLC` retiré →
    // `…\VideoLAN` vide → balayé ; les .lnk de `…\Programs\MonApp` retirés →
    // MonApp vide → balayé). On ne recycle qu'un dossier réellement vide (0
    // entrée, jamais un dossier qui abrite encore autre chose) et jamais une
    // racine de zone (la garde la refuse) : le balayage s'arrête donc de lui-même
    // à `Program Files`, `%TEMP%`, au Bureau, aux racines du menu Démarrer, etc.
    let mut frontier: BTreeSet<String> = items
        .iter()
        .filter(|oc| oc.status == ItemStatus::Recycled)
        .filter_map(|oc| Path::new(&oc.path).parent().map(|p| p.to_string_lossy().to_string()))
        .collect();
    let mut extra = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    while let Some(dir) = frontier.pop_first() {
        if !seen.insert(dir.to_lowercase()) {
            continue;
        }
        if guard.forbidden(ResidueKind::Folder, &dir) || !is_empty_dir(&dir) {
            continue;
        }
        if recycler.recycle(&dir).is_ok() {
            if let Some(parent) = Path::new(&dir).parent() {
                frontier.insert(parent.to_string_lossy().to_string());
            }
            extra.push(ItemOutcome {
                kind: ResidueKind::Folder,
                category: Category::Files,
                path: dir,
                label: "Dossier devenu vide après le retrait".into(),
                value_name: None,
                status: ItemStatus::Recycled,
                backup: None,
            });
        }
    }
    extra
}

fn is_empty_dir(path: &str) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    // Une jonction n'est jamais « un dossier devenu vide » : `read_dir` lirait à
    // travers elle et jugerait sur le contenu de sa cible, pas du lien. On refuse
    // donc de la balayer — piège 12, on retirerait le lien sur la foi de sa cible.
    // `measure` et les finders appliquent déjà ce saut ; c'était la seule passe
    // qui y échappait.
    if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return false;
    }
    std::fs::read_dir(path).is_ok_and(|mut it| it.next().is_none())
}

/// La passe registre, sœur de celle des dossiers : une clé d'éditeur
/// (`SOFTWARE\Bytedance`) vidée de tous ses enfants par le retrait part à son
/// tour, en **remontant** tant que le parent se vide. Retenue seulement si elle
/// est réellement vide (aucune sous-clé, aucune valeur) et jamais une clé
/// interdite — la garde (`forbidden_registry`) refuse la ruche, `SOFTWARE` nu et
/// les conteneurs partagés (Classes, Uninstall, Run…), donc le balayage s'arrête
/// de lui-même sous la clé de l'éditeur. Chaque clé emportée est exportée en .reg
/// d'abord, comme toute suppression registre, pour que l'annulation la recrée.
fn sweep_empty_registry_parents(
    items: &[ItemOutcome],
    guard: &Guard,
    op_dir: &Path,
    mut next_index: usize,
) -> Vec<ItemOutcome> {
    let mut frontier: BTreeSet<String> = items
        .iter()
        .filter(|oc| oc.status == ItemStatus::Removed && oc.kind == ResidueKind::RegistryKey)
        .filter_map(|oc| registry_parent(&oc.path))
        .collect();
    let mut extra = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    while let Some(key) = frontier.pop_first() {
        if !seen.insert(key.to_lowercase()) {
            continue;
        }
        if guard.forbidden(ResidueKind::RegistryKey, &key) || !is_empty_key(&key) {
            continue;
        }
        let filename = format!("{next_index:02}-{}.reg", crate::appdata::slug(&registry_leaf(&key)));
        if registry::export_key(&key, &op_dir.join(&filename)).is_err() {
            continue;
        }
        if registry::delete_key(&key).is_err() {
            continue;
        }
        next_index += 1;
        if let Some(parent) = registry_parent(&key) {
            frontier.insert(parent);
        }
        extra.push(ItemOutcome {
            kind: ResidueKind::RegistryKey,
            category: Category::Registry,
            path: key,
            label: "Clé d'éditeur devenue vide après le retrait".into(),
            value_name: None,
            status: ItemStatus::Removed,
            backup: Some(filename),
        });
    }
    extra
}

/// Le parent d'un chemin d'affichage `HKEY_…\a\b\c` → `HKEY_…\a\b`, ou None si le
/// parent tomberait sur la ruche nue (`HKEY_LOCAL_MACHINE`) — jamais un candidat.
fn registry_parent(display: &str) -> Option<String> {
    let (head, _) = display.rsplit_once('\\')?;
    head.contains('\\').then(|| head.to_string())
}

fn registry_leaf(display: &str) -> String {
    display.rsplit_once('\\').map_or(display, |(_, leaf)| leaf).to_string()
}

/// La clé n'a plus ni sous-clé ni valeur — une coquille sûre à retirer.
fn is_empty_key(display: &str) -> bool {
    let Some((root, sub)) = crate::registry::split_display(display) else {
        return false;
    };
    crate::registry::Key::open(root, sub, crate::registry::View::Force64)
        .is_some_and(|k| k.subkey_names().is_empty() && k.value_names().is_empty())
}

fn outcome(item: &RemovalItem, status: ItemStatus, backup: Option<String>) -> ItemOutcome {
    ItemOutcome {
        kind: item.kind,
        category: item.category,
        path: item.path.clone(),
        label: item.label.clone(),
        value_name: item.value_name.clone(),
        status,
        backup,
    }
}

fn seed_from(target: &RemovalTarget) -> ScanSeed {
    ScanSeed {
        name: target.name.clone(),
        publisher: target.publisher.clone(),
        install_dir: target.install_dir.clone(),
        registry_key: target.registry_key.clone(),
        executables: Vec::new(),
        captured_shortcuts: Vec::new(),
    }
}

fn undo_note(registry_restored: usize, registry_failed: usize, files: usize, system: usize) -> String {
    let mut parts = Vec::new();
    if registry_restored > 0 {
        parts.push(format!("{registry_restored} clé(s) de registre réimportée(s)"));
    }
    if registry_failed > 0 {
        parts.push(format!("{registry_failed} clé(s) non réimportée(s)"));
    }
    if files > 0 {
        parts.push(format!(
            "{files} fichier(s) à ressortir de la corbeille (la restauration automatique n'est pas garantie)"
        ));
    }
    if system > 0 {
        parts.push(format!(
            "{system} objet(s) système non recréé(s) — leur définition reste au journal, réimportable à la main"
        ));
    }
    if parts.is_empty() {
        "Rien à annuler.".into()
    } else {
        parts.join(" · ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::{Key, View, HKEY_CURRENT_USER};
    use std::process::Command;

    fn reg_add(root_sub: &str, extra: &[&str]) {
        let ok = Command::new("reg")
            .arg("add")
            .arg(root_sub)
            .args(extra)
            .arg("/f")
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "reg add {root_sub}");
    }

    fn hkcu_key_exists(sub: &str) -> bool {
        Key::open(HKEY_CURRENT_USER, sub, View::Force64).is_some()
    }

    fn hkcu_value(sub: &str, name: &str) -> Option<String> {
        Key::open(HKEY_CURRENT_USER, sub, View::Force64).and_then(|k| k.string(name))
    }

    /// Le bout-en-bout de la phase 5 sur une cible jetable (un dossier %TEMP% et
    /// des clés HKCU — aucun droit admin requis) : pré-vol, sauvegarde, corbeille
    /// et suppression registre, passe des parents vides, journal, puis annulation
    /// qui réimporte le registre à l'identique.
    #[test]
    fn retrait_reversible_bout_en_bout() {
        let _serial = crate::testlock::serial();
        let pid = std::process::id();

        let temp = std::env::temp_dir().join(format!("exerese-remove-{pid}"));
        let app = temp.join("app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join("data.bin"), b"x").unwrap();
        let app_s = app.to_string_lossy().to_string();
        let temp_s = temp.to_string_lossy().to_string();

        let key_sub = format!(r"SOFTWARE\exerese-remove-{pid}-key");
        let val_sub = format!(r"SOFTWARE\exerese-remove-{pid}-val");
        reg_add(&format!(r"HKCU\{key_sub}"), &["/v", "Marker", "/t", "REG_SZ", "/d", "here"]);
        reg_add(&format!(r"HKCU\{val_sub}"), &["/v", "Keep", "/t", "REG_SZ", "/d", "keep"]);
        reg_add(&format!(r"HKCU\{val_sub}"), &["/v", "Drop", "/t", "REG_SZ", "/d", "drop"]);
        let key_display = format!(r"HKEY_CURRENT_USER\{key_sub}");
        let val_display = format!(r"HKEY_CURRENT_USER\{val_sub}");

        let request = RemovalRequest {
            target: RemovalTarget {
                name: format!("exerese-remove-{pid}"),
                publisher: None,
                install_dir: None,
                registry_key: None,
            },
            items: vec![
                RemovalItem {
                    kind: ResidueKind::Folder,
                    category: Category::Files,
                    path: app_s.clone(),
                    label: "app".into(),
                    value_name: None,
                },
                RemovalItem {
                    kind: ResidueKind::RegistryKey,
                    category: Category::Registry,
                    path: key_display.clone(),
                    label: "clé".into(),
                    value_name: None,
                },
                RemovalItem {
                    kind: ResidueKind::RegistryValue,
                    category: Category::Startup,
                    path: val_display.clone(),
                    label: "Drop".into(),
                    value_name: Some("Drop".into()),
                },
            ],
            restore_point: false,
        };

        let record = perform(request).expect("perform");

        // Fichiers : le dossier part à la corbeille, et son parent devenu vide aussi.
        assert!(!files::exists(&app_s), "le dossier app doit être retiré");
        assert!(!files::exists(&temp_s), "le parent devenu vide doit être balayé");
        // Registre : la clé entière disparaît ; l'autre clé reste, sans sa valeur Drop.
        assert!(!hkcu_key_exists(&key_sub), "la clé doit être supprimée");
        assert!(hkcu_key_exists(&val_sub), "la clé de valeurs doit rester");
        assert_eq!(hkcu_value(&val_sub, "Keep").as_deref(), Some("keep"));
        assert!(hkcu_value(&val_sub, "Drop").is_none(), "la valeur Drop doit être supprimée");

        let by_path = |p: &str| record.items.iter().find(|i| i.path.eq_ignore_ascii_case(p)).unwrap();
        assert_eq!(by_path(&app_s).status, ItemStatus::Recycled);
        assert_eq!(by_path(&key_display).status, ItemStatus::Removed);
        assert!(by_path(&key_display).backup.is_some(), "la clé doit avoir un .reg");
        assert_eq!(by_path(&val_display).status, ItemStatus::Removed);

        // Journal : manifeste + les .reg de sauvegarde présents sur disque.
        let op_dir = crate::appdata::dir("operations").unwrap().join(&record.id);
        assert!(op_dir.join("manifest.json").exists(), "manifeste écrit");
        for item in &record.items {
            if let Some(backup) = &item.backup {
                assert!(op_dir.join(backup).exists(), "sauvegarde {backup} sur disque");
            }
        }

        // Annulation : le registre revient exactement.
        let undone = undo(record.id.clone()).expect("undo");
        assert!(undone.registry_restored >= 2, "clé + valeur réimportées");
        assert!(hkcu_key_exists(&key_sub), "la clé doit être restaurée");
        assert_eq!(hkcu_value(&key_sub, "Marker").as_deref(), Some("here"));
        assert_eq!(hkcu_value(&val_sub, "Drop").as_deref(), Some("drop"), "Drop doit revenir");
        assert!(undone.files_in_recycle_bin >= 1, "au moins un fichier compté en corbeille");

        // Ménage des clés de test (les fichiers restent en corbeille, comme prévu).
        for sub in [&key_sub, &val_sub] {
            let _ = Command::new("reg").args(["delete", &format!(r"HKCU\{sub}"), "/f"]).output();
        }
        let _ = std::fs::remove_dir_all(&temp);
    }

    /// Bout-en-bout d'un objet système sans droits admin : une tâche planifiée
    /// par-utilisateur, créée via schtasks, dont l'action pointe dans un dossier
    /// jetable. Le scan doit la retrouver (lien au dossier d'installation), le
    /// retrait la supprimer pour de bon en journalisant son XML.
    #[test]
    fn retrait_tache_planifiee_bout_en_bout() {
        let _serial = crate::testlock::serial();
        let pid = std::process::id();

        let raw = std::env::temp_dir().join(format!("exerese-task-{pid}"));
        std::fs::create_dir_all(&raw).unwrap();
        // Forme longue comme en production (cf. le résolveur) : sur le runner CI,
        // un %TEMP% en 8.3 ne matcherait pas l'action de la tâche, redéployée en long.
        let raw_str = raw.to_string_lossy().into_owned();
        let dir = std::path::PathBuf::from(crate::inventory::resolve::long_path(&raw_str).unwrap_or(raw_str));
        let exe = dir.join("widget.exe");
        std::fs::write(&exe, b"x").unwrap();
        let task = format!(r"\exerese-test-{pid}");

        let created = Command::new("schtasks")
            .args(["/create", "/tn", &task, "/tr", &exe.to_string_lossy(), "/sc", "ONCE", "/st", "23:59", "/f"])
            .output()
            .is_ok_and(|o| o.status.success());
        if !created {
            println!("schtasks indisponible — test ignoré");
            std::fs::remove_dir_all(&dir).ok();
            return;
        }

        let inventory = crate::inventory::collect().expect("inventaire");
        let seed = ScanSeed {
            name: format!("Widget {pid}"),
            publisher: None,
            install_dir: Some(dir.to_string_lossy().to_string()),
            registry_key: None,
            executables: vec![exe.to_string_lossy().to_string()],
            captured_shortcuts: vec![],
        };
        let report = crate::scan::run(&seed, &inventory);
        let found = report.residues.iter().find(|r| r.kind == ResidueKind::ScheduledTask);
        assert!(found.is_some(), "le scan doit retrouver la tâche liée au dossier d'installation");
        let residue = found.unwrap();
        assert!(residue.protected.is_none(), "la tâche n'est pas vétôtée");

        let request = RemovalRequest {
            target: RemovalTarget {
                name: seed.name.clone(),
                publisher: None,
                install_dir: seed.install_dir.clone(),
                registry_key: None,
            },
            items: vec![RemovalItem {
                kind: ResidueKind::ScheduledTask,
                category: Category::System,
                path: residue.path.clone(),
                label: residue.label.clone(),
                value_name: None,
            }],
            restore_point: false,
        };
        let record = perform(request).expect("perform");
        let outcome = &record.items[0];
        assert_eq!(outcome.status, ItemStatus::Removed, "la tâche doit être retirée");
        let backup = outcome.backup.as_ref().expect("le XML de la tâche est journalisé");
        let op_dir = crate::appdata::dir("operations").unwrap().join(&record.id);
        assert!(op_dir.join(backup).exists(), "le XML journalisé est sur disque");

        let still = Command::new("schtasks")
            .args(["/query", "/tn", &task])
            .output()
            .is_ok_and(|o| o.status.success());
        assert!(!still, "la tâche ne doit plus exister");

        let _ = Command::new("schtasks").args(["/delete", "/tn", &task, "/f"]).output();
        std::fs::remove_dir_all(&dir).ok();
    }

    /// La reprise élevée en vase clos, sans UAC réel : un journal dont trois items
    /// sont marqués « droits requis » mais visent des cibles retirables sans admin
    /// (dossier %TEMP%, clés HKCU). `replay_from_dir` doit rejouer ces seuls items,
    /// les faire passer à corbeille / retiré, et réécrire le journal sans laisser
    /// d'attente. Le vrai chemin élevé (zone machine + UAC) reste utilisateur.
    #[test]
    fn reprise_elevee_rejoue_les_items_en_attente() {
        let _serial = crate::testlock::serial();
        let pid = std::process::id();

        let work = std::env::temp_dir().join(format!("exerese-elevate-{pid}"));
        let app = work.join("app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join("data.bin"), b"x").unwrap();
        let app_s = app.to_string_lossy().to_string();

        // Dossier d'opération à part, pour qu'aucune passe des parents vides ne le balaie.
        let op_dir = std::env::temp_dir().join(format!("exerese-elevate-op-{pid}"));
        std::fs::create_dir_all(&op_dir).unwrap();

        let key_sub = format!(r"SOFTWARE\exerese-elevate-{pid}-key");
        let val_sub = format!(r"SOFTWARE\exerese-elevate-{pid}-val");
        reg_add(&format!(r"HKCU\{key_sub}"), &["/v", "Marker", "/t", "REG_SZ", "/d", "here"]);
        reg_add(&format!(r"HKCU\{val_sub}"), &["/v", "Drop", "/t", "REG_SZ", "/d", "drop"]);
        let key_display = format!(r"HKEY_CURRENT_USER\{key_sub}");
        let val_display = format!(r"HKEY_CURRENT_USER\{val_sub}");

        let pending =
            |kind: ResidueKind, category: Category, path: &str, label: &str, value_name: Option<String>| {
                ItemOutcome {
                    kind,
                    category,
                    path: path.to_string(),
                    label: label.to_string(),
                    value_name,
                    status: ItemStatus::NeedsElevation,
                    backup: None,
                }
            };
        let record = OperationRecord {
            id: format!("elevate-{pid}"),
            target: RemovalTarget {
                name: format!("exerese-elevate-{pid}"),
                publisher: None,
                install_dir: None,
                registry_key: None,
            },
            started_at: "2026-07-12 00:00:00".into(),
            restore_point: "non demandé".into(),
            items: vec![
                pending(ResidueKind::Folder, Category::Files, &app_s, "app", None),
                pending(ResidueKind::RegistryKey, Category::Registry, &key_display, "clé", None),
                pending(ResidueKind::RegistryValue, Category::Startup, &val_display, "Drop", Some("Drop".into())),
            ],
            undone_at: None,
        };
        journal::write(&op_dir, &record).expect("journal initial");

        let replayed = replay_from_dir(&op_dir).expect("replay");

        let by_path = |p: &str| replayed.items.iter().find(|i| i.path.eq_ignore_ascii_case(p)).unwrap();
        assert_eq!(by_path(&app_s).status, ItemStatus::Recycled, "le dossier doit partir à la corbeille");
        assert_eq!(by_path(&key_display).status, ItemStatus::Removed, "la clé doit être retirée");
        assert!(by_path(&key_display).backup.is_some(), "la clé retirée doit garder son .reg");
        assert_eq!(by_path(&val_display).status, ItemStatus::Removed, "la valeur doit être retirée");

        // Les cibles ont réellement disparu.
        assert!(!files::exists(&app_s), "le dossier ne doit plus exister");
        assert!(!hkcu_key_exists(&key_sub), "la clé ne doit plus exister");
        assert!(hkcu_value(&val_sub, "Drop").is_none(), "la valeur Drop doit être supprimée");

        // Le journal réécrit ne laisse plus rien en attente, et ses sauvegardes sont sur disque.
        let reread = journal::read(&op_dir).expect("journal réécrit");
        assert!(
            reread.items.iter().all(|i| i.status != ItemStatus::NeedsElevation),
            "plus aucun item ne doit rester en attente d'élévation"
        );
        for item in &reread.items {
            if let Some(backup) = &item.backup {
                assert!(op_dir.join(backup).exists(), "sauvegarde {backup} sur disque");
            }
        }

        for sub in [&key_sub, &val_sub] {
            let _ = Command::new("reg").args(["delete", &format!(r"HKCU\{sub}"), "/f"]).output();
        }
        std::fs::remove_dir_all(&work).ok();
        std::fs::remove_dir_all(&op_dir).ok();
    }

    /// La reprise élevée refuse tôt — avant tout UAC — quand rien n'attend les
    /// droits administrateur : inutile de déranger l'utilisateur pour rien. Le
    /// garde-fou est testable ; le déclenchement réel de l'UAC ne l'est pas.
    #[test]
    fn elevate_operation_refuse_sans_item_en_attente() {
        let _serial = crate::testlock::serial();
        let id = format!("exerese-noelev-{}", std::process::id());
        let op_dir = crate::appdata::dir("operations").unwrap().join(&id);
        std::fs::create_dir_all(&op_dir).unwrap();

        let record = OperationRecord {
            id: id.clone(),
            target: RemovalTarget { name: id.clone(), publisher: None, install_dir: None, registry_key: None },
            started_at: "2026-07-12 00:00:00".into(),
            restore_point: "non demandé".into(),
            items: vec![ItemOutcome {
                kind: ResidueKind::RegistryValue,
                category: Category::Startup,
                path: r"HKEY_CURRENT_USER\SOFTWARE\exerese-absent".into(),
                label: "x".into(),
                value_name: Some("x".into()),
                status: ItemStatus::Skipped("déjà absent".into()),
                backup: None,
            }],
            undone_at: None,
        };
        journal::write(&op_dir, &record).unwrap();

        match elevate_operation(id) {
            Ok(_) => panic!("la reprise ne doit pas s'élever sans item en attente"),
            Err(err) => assert!(err.contains("attend"), "message inattendu : {err}"),
        }

        std::fs::remove_dir_all(&op_dir).ok();
    }

    /// Gap 3 : la clé d'éditeur vidée de son seul enfant par le retrait est
    /// balayée à son tour, sauvegardée en .reg. On retire la clé de l'app sous une
    /// clé éditeur jetable (HKCU, sans admin) ; l'éditeur devenu vide part avec.
    #[test]
    fn balaye_la_cle_editeur_devenue_vide() {
        let _serial = crate::testlock::serial();
        let pid = std::process::id();
        let pub_sub = format!(r"SOFTWARE\Exerese-Pub-{pid}");
        let app_sub = format!(r"{pub_sub}\App");
        reg_add(&format!(r"HKCU\{app_sub}"), &["/v", "Marker", "/t", "REG_SZ", "/d", "x"]);
        let app_display = format!(r"HKEY_CURRENT_USER\{app_sub}");
        let pub_display = format!(r"HKEY_CURRENT_USER\{pub_sub}");

        let request = RemovalRequest {
            target: RemovalTarget {
                name: format!("App {pid}"),
                publisher: Some(format!("Exerese-Pub-{pid}")),
                install_dir: None,
                registry_key: None,
            },
            items: vec![RemovalItem {
                kind: ResidueKind::RegistryKey,
                category: Category::Registry,
                path: app_display.clone(),
                label: "App".into(),
                value_name: None,
            }],
            restore_point: false,
        };
        let record = perform(request).expect("perform");

        assert!(!hkcu_key_exists(&app_sub), "la clé App doit être retirée");
        assert!(!hkcu_key_exists(&pub_sub), "la clé éditeur vidée doit être balayée");
        let swept = record
            .items
            .iter()
            .find(|i| i.path.eq_ignore_ascii_case(&pub_display))
            .expect("la clé éditeur balayée doit figurer au journal");
        assert_eq!(swept.status, ItemStatus::Removed);
        assert!(swept.backup.is_some(), "la clé balayée garde sa sauvegarde .reg");

        let _ = Command::new("reg").args(["delete", &format!(r"HKCU\{pub_sub}"), "/f"]).output();
    }

    /// Gap 3, l'autre versant : une clé éditeur qui abrite encore une autre
    /// sous-clé n'est jamais balayée — l'emptiness est le seul garde-fou.
    #[test]
    fn ne_balaye_pas_une_cle_editeur_encore_peuplee() {
        let _serial = crate::testlock::serial();
        let pid = std::process::id();
        let pub_sub = format!(r"SOFTWARE\Exerese-PubPlein-{pid}");
        let app_sub = format!(r"{pub_sub}\App");
        let sibling_sub = format!(r"{pub_sub}\Autre");
        reg_add(&format!(r"HKCU\{app_sub}"), &["/v", "M", "/t", "REG_SZ", "/d", "x"]);
        reg_add(&format!(r"HKCU\{sibling_sub}"), &["/v", "M", "/t", "REG_SZ", "/d", "x"]);
        let app_display = format!(r"HKEY_CURRENT_USER\{app_sub}");

        let request = RemovalRequest {
            target: RemovalTarget {
                name: format!("App {pid}"),
                publisher: Some(format!("Exerese-PubPlein-{pid}")),
                install_dir: None,
                registry_key: None,
            },
            items: vec![RemovalItem {
                kind: ResidueKind::RegistryKey,
                category: Category::Registry,
                path: app_display.clone(),
                label: "App".into(),
                value_name: None,
            }],
            restore_point: false,
        };
        perform(request).expect("perform");

        assert!(!hkcu_key_exists(&app_sub), "la clé App doit être retirée");
        assert!(hkcu_key_exists(&pub_sub), "l'éditeur garde son autre sous-clé — jamais balayé");
        assert!(hkcu_key_exists(&sibling_sub), "la sous-clé sœur reste intacte");

        let _ = Command::new("reg").args(["delete", &format!(r"HKCU\{pub_sub}"), "/f"]).output();
    }

    /// Piège 12, la passe des parents vides : une jonction pointant sur un dossier
    /// vide ne doit jamais compter comme « vide » — sinon le balayage recyclerait
    /// le lien sur la foi de sa cible. On la fabrique avec `mklink /J` (sans admin).
    #[test]
    fn is_empty_dir_ne_suit_pas_une_jonction() {
        let pid = std::process::id();
        let root = std::env::temp_dir().join(format!("exerese-junction-{pid}"));
        let target = root.join("target");
        let real_empty = root.join("empty");
        let link = root.join("link");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::create_dir_all(&real_empty).unwrap();

        let made = Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(&link)
            .arg(&target)
            .output()
            .is_ok_and(|o| o.status.success());
        if !made {
            std::fs::remove_dir_all(&root).ok();
            println!("mklink indisponible — test ignoré");
            return;
        }

        assert!(is_empty_dir(&real_empty.to_string_lossy()), "un vrai dossier vide est balayable");
        assert!(
            !is_empty_dir(&link.to_string_lossy()),
            "une jonction vers un dossier vide n'est jamais jugée vide (piège 12)"
        );

        std::fs::remove_dir(&link).ok();
        std::fs::remove_dir_all(&root).ok();
    }
}
