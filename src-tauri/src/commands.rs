use std::collections::HashMap;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows::core::{w, PCWSTR};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE,
    REG_SZ,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::inventory::{self, icons, Inventory};
use crate::process::{self, RunningProcess};
use crate::registry::HKEY_CURRENT_USER;
use crate::remove::{self, ItemStatus, OperationRecord, RemovalRequest, UndoOutcome};
use crate::scan::{self, Category, ScanReport, ScanSeed};
use crate::settings;
use crate::uninstall::{self, RemovalProbe, UninstallRequest, UninstallSnapshot, UninstallStart};

#[tauri::command]
pub async fn list_programs() -> Result<Inventory, String> {
    tauri::async_runtime::spawn_blocking(inventory::collect)
        .await
        .map_err(|e| format!("Inventaire interrompu : {e}"))?
}

#[tauri::command]
pub async fn start_uninstall(program: UninstallRequest) -> Result<UninstallStart, String> {
    tauri::async_runtime::spawn_blocking(move || uninstall::start(program))
        .await
        .map_err(|e| format!("Désinstallation interrompue : {e}"))?
}

#[tauri::command]
pub async fn is_removed(probe: RemovalProbe) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || uninstall::is_removed(&probe))
        .await
        .map_err(|e| format!("Vérification interrompue : {e}"))
}

/// Scan des résidus après une désinstallation native (flux réel) : le seed
/// vient de l'instantané pris avant le lancement. Dry-run — le rapport est
/// renvoyé et archivé, rien n'est supprimé.
#[tauri::command]
pub async fn scan_snapshot(snapshot: UninstallSnapshot) -> Result<ScanReport, String> {
    scan_from(ScanSeed::from_snapshot(&snapshot)).await
}

/// Aperçu des résidus d'un programme encore installé, sans le désinstaller.
#[tauri::command]
pub async fn scan_installed(program: UninstallRequest) -> Result<ScanReport, String> {
    scan_from(ScanSeed::from_request(&program)).await
}

/// Retrait forcé (phase 7) : amorce un scan pour un programme sans désinstalleur
/// exploitable — un orphelin ou un portable — depuis un dossier ou un exécutable
/// pointé. `forced::seed_from_path` rejette d'emblée une cible dangereuse (zone
/// partagée, programme installé sain). Dry-run comme les autres ; le retrait
/// éventuel passe par la revue.
#[tauri::command]
pub async fn scan_path(path: String) -> Result<ScanReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let inventory = inventory::collect()?;
        let seed = crate::forced::seed_from_path(&path, &inventory)?;
        let report = tailor(scan::run(&seed, &inventory));
        let _ = scan::persist(&report);
        Ok(report)
    })
    .await
    .map_err(|e| format!("Scan interrompu : {e}"))?
}

async fn scan_from(seed: ScanSeed) -> Result<ScanReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let inventory = inventory::collect()?;
        let report = tailor(scan::run(&seed, &inventory));
        let _ = scan::persist(&report);
        Ok(report)
    })
    .await
    .map_err(|e| format!("Scan interrompu : {e}"))?
}

/// Applique les préférences au rapport avant persistance et affichage. Le moteur
/// reste pur et trouve tout ; c'est ici, à la frontière, que le choix utilisateur
/// « ne pas montrer les traces cosmétiques » s'exerce — jamais dans le scoring.
fn tailor(mut report: ScanReport) -> ScanReport {
    if !settings::load().scan_traces {
        report.residues.retain(|r| r.category != Category::Traces);
    }
    report
}

/// Taille récupérable d'un fichier ou d'un dossier, à la demande : les dossiers
/// peuvent être lourds, la revue les calcule donc en différé, item par item.
#[tauri::command]
pub async fn directory_size(path: String) -> Result<u64, String> {
    tauri::async_runtime::spawn_blocking(move || measure(Path::new(&path)))
        .await
        .map_err(|e| format!("Calcul de taille interrompu : {e}"))
}

/// Les processus qui tournent encore depuis le dossier d'installation : leurs
/// fichiers sont verrouillés tant qu'ils sont ouverts.
#[tauri::command]
pub async fn processes_in_dir(dir: String) -> Result<Vec<RunningProcess>, String> {
    tauri::async_runtime::spawn_blocking(move || process::find_in_dir(&dir))
        .await
        .map_err(|e| format!("Détection des processus interrompue : {e}"))
}

#[tauri::command]
pub async fn close_process(pid: u32, force: bool) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || process::close(pid, force))
        .await
        .map_err(|e| format!("Fermeture interrompue : {e}"))?
}

/// Le retrait réversible d'une sélection revue (phase 5) : pré-vol, sauvegarde,
/// corbeille / suppression, journal. Renvoie l'opération journalisée.
#[tauri::command]
pub async fn perform_removal(request: RemovalRequest) -> Result<OperationRecord, String> {
    let outcome = tauri::async_runtime::spawn_blocking(move || remove::perform(request))
        .await
        .map_err(|e| format!("Retrait interrompu : {e}"))?;
    match &outcome {
        Ok(op) => crate::log::line(&format!("Retrait {}", removal_summary(op))),
        Err(e) => crate::log::line(&format!("Retrait en échec : {e}")),
    }
    outcome
}

/// Résumé d'une opération pour le journal de diagnostic : combien retirés, en
/// attente d'élévation, échoués, ignorés — la vue d'ensemble, les détails item
/// par item restant dans le manifeste d'opération.
fn removal_summary(op: &OperationRecord) -> String {
    let (mut done, mut pending, mut failed, mut skipped) = (0, 0, 0, 0);
    for item in &op.items {
        match &item.status {
            ItemStatus::Recycled | ItemStatus::Removed => done += 1,
            ItemStatus::NeedsElevation => pending += 1,
            ItemStatus::Failed(_) => failed += 1,
            ItemStatus::Skipped(_) | ItemStatus::Refused(_) => skipped += 1,
        }
    }
    format!(
        "« {} » [{}] : {done} retiré(s), {pending} en attente, {failed} échec(s), {skipped} ignoré(s)",
        op.target.name, op.id
    )
}

#[tauri::command]
pub async fn undo_operation(operation_id: String) -> Result<UndoOutcome, String> {
    let id = operation_id.clone();
    let outcome = tauri::async_runtime::spawn_blocking(move || remove::undo(operation_id))
        .await
        .map_err(|e| format!("Annulation interrompue : {e}"))?;
    match &outcome {
        Ok(u) => crate::log::line(&format!("Annulation [{id}] : {}", u.note)),
        Err(e) => crate::log::line(&format!("Annulation en échec [{id}] : {e}")),
    }
    outcome
}

/// Reprend en administrateur les items en zone machine d'une opération (phase 5,
/// dernière brique) : relance élevée avec reprise via l'UAC, attente, puis renvoi
/// du journal réécrit. Bloque le temps de la relance — d'où `spawn_blocking`.
#[tauri::command]
pub async fn elevate_operation(operation_id: String) -> Result<OperationRecord, String> {
    let id = operation_id.clone();
    let outcome = tauri::async_runtime::spawn_blocking(move || remove::elevate_operation(operation_id))
        .await
        .map_err(|e| format!("Élévation interrompue : {e}"))?;
    match &outcome {
        Ok(op) => crate::log::line(&format!("Élévation {}", removal_summary(op))),
        Err(e) => crate::log::line(&format!("Élévation en échec [{id}] : {e}")),
    }
    outcome
}

#[tauri::command]
pub async fn list_operations() -> Result<Vec<OperationRecord>, String> {
    tauri::async_runtime::spawn_blocking(remove::history)
        .await
        .map_err(|e| format!("Historique interrompu : {e}"))?
}

/// Ouvre la corbeille — le repli honnête de l'annulation : les fichiers y
/// attendent, la restauration programmatique n'étant pas garantie.
#[tauri::command]
pub async fn open_recycle_bin() -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(|| {
        let launched = unsafe {
            ShellExecuteW(None, w!("open"), w!("shell:RecycleBinFolder"), None, None, SW_SHOWNORMAL)
        };
        if launched.0 as isize <= 32 {
            Err("La corbeille n'a pas pu être ouverte.".to_string())
        } else {
            Ok(())
        }
    })
    .await
    .map_err(|e| format!("Ouverture interrompue : {e}"))?
}

/// Ouvre le dossier des journaux de diagnostic dans l'Explorateur — le point
/// d'accès depuis les réglages.
#[tauri::command]
pub async fn open_logs_dir() -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(|| {
        let dir = crate::log::dir()?;
        let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let launched = unsafe {
            ShellExecuteW(None, w!("open"), PCWSTR(wide.as_ptr()), None, None, SW_SHOWNORMAL)
        };
        if launched.0 as isize <= 32 {
            Err("Le dossier des journaux n'a pas pu être ouvert.".to_string())
        } else {
            Ok(())
        }
    })
    .await
    .map_err(|e| format!("Ouverture interrompue : {e}"))?
}

/// Somme récursive des tailles, sans jamais suivre un point de reparse (piège
/// 12) : une jonction ne pèse que pour elle-même, jamais pour sa cible.
fn measure(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if is_reparse_point(&meta) {
        return 0;
    }
    if meta.is_file() {
        return meta.len();
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    entries.flatten().map(|e| measure(&e.path())).sum()
}

fn is_reparse_point(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measure_somme_recursivement_fichiers_et_sous_dossiers() {
        let dir = std::env::temp_dir().join(format!("exerese-measure-{}", std::process::id()));
        let sub = dir.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(dir.join("a.bin"), vec![0u8; 1000]).unwrap();
        std::fs::write(dir.join("b.bin"), vec![0u8; 500]).unwrap();
        std::fs::write(sub.join("c.bin"), vec![0u8; 200]).unwrap();

        assert_eq!(measure(&dir), 1700);
        assert_eq!(measure(&dir.join("a.bin")), 1000);
        assert_eq!(measure(Path::new(r"C:\__exerese_chemin_absent__")), 0);

        std::fs::remove_dir_all(&dir).ok();
    }
}

#[tauri::command]
pub async fn load_icons(items: Vec<icons::IconQuery>) -> Result<HashMap<String, String>, String> {
    tauri::async_runtime::spawn_blocking(move || icons::load(items))
        .await
        .map_err(|e| format!("Extraction des icônes interrompue : {e}"))?
}

/// Ouvre regedit sur une clé, via le mécanisme LastKey de regedit lui-même.
#[tauri::command]
pub async fn open_registry_key(key: String) -> Result<(), String> {
    if !key.starts_with(r"HKEY_LOCAL_MACHINE\") && !key.starts_with(r"HKEY_CURRENT_USER\") {
        return Err("Clé hors périmètre.".to_string());
    }
    tauri::async_runtime::spawn_blocking(move || {
        set_regedit_last_key(&format!(r"Ordinateur\{key}"))
            .or_else(|_| set_regedit_last_key(&format!(r"Computer\{key}")))?;
        let launched = unsafe {
            ShellExecuteW(None, w!("open"), w!("regedit.exe"), None, None, SW_SHOWNORMAL)
        };
        if launched.0 as isize <= 32 {
            return Err("Regedit n'a pas pu être ouvert (élévation refusée ?).".to_string());
        }
        Ok(())
    })
    .await
    .map_err(|e| format!("Ouverture interrompue : {e}"))?
}

fn set_regedit_last_key(value: &str) -> Result<(), String> {
    const REGEDIT_SETTINGS: PCWSTR =
        w!(r"Software\Microsoft\Windows\CurrentVersion\Applets\Regedit");
    unsafe {
        let mut key = HKEY::default();
        let status = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            REGEDIT_SETTINGS,
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut key,
            None,
        );
        if status.is_err() {
            return Err("Impossible d'écrire la position regedit.".to_string());
        }
        let wide: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes: &[u8] = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
        let status = RegSetValueExW(key, w!("LastKey"), None, REG_SZ, Some(bytes));
        let _ = RegCloseKey(key);
        if status.is_err() {
            return Err("Impossible d'écrire la position regedit.".to_string());
        }
        Ok(())
    }
}
