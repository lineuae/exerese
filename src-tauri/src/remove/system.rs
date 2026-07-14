//! Retrait des objets système (phase 7) : services (SCM) et tâches planifiées.
//! Pas de corbeille possible — on journalise d'abord leur définition complète
//! (config du service, XML de la tâche), puis on retire via l'API officielle.
//! La sauvegarde précède toujours le retrait ; un objet dont la définition n'a
//! pas pu être écrite n'est jamais supprimé.
//!
//! L'annulation ne les recrée pas automatiquement (une relance élevée serait
//! nécessaire pour un service, la ré-inscription d'une tâche est délicate) : la
//! définition reste au journal, réimportable à la main. C'est la dégradation
//! honnête que la spec prévoit pour ces objets sans corbeille.

use std::path::Path;

use serde::Serialize;
use windows::core::{BSTR, PCWSTR, PWSTR};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
use windows::Win32::System::Services::{
    CloseServiceHandle, ControlService, DeleteService, OpenSCManagerW, OpenServiceW,
    QueryServiceConfigW, QUERY_SERVICE_CONFIGW, SC_MANAGER_CONNECT, SERVICE_QUERY_CONFIG,
    SERVICE_QUERY_STATUS, SERVICE_STATUS, SERVICE_STOP,
};
use windows::Win32::System::TaskScheduler::{ITaskService, TaskScheduler};
use windows::Win32::System::Variant::VARIANT;

use super::{status_from, ItemStatus, OpError, RemovalItem};
use crate::scan::ResidueKind;

const DELETE: u32 = 0x0001_0000;
const SERVICE_CONTROL_STOP: u32 = 1;

pub fn still_present(item: &RemovalItem) -> bool {
    match item.kind {
        ResidueKind::Service => unsafe { service_exists(&item.path) },
        ResidueKind::ScheduledTask => unsafe { task_exists(&item.path) },
        // Une famille non gérée (pare-feu) ne doit jamais être déclarée « déjà
        // absente » — elle n'aurait pas dû arriver jusqu'ici de toute façon.
        _ => true,
    }
}

pub fn remove(item: &RemovalItem, index: usize, op_dir: &Path) -> (ItemStatus, Option<String>) {
    match item.kind {
        ResidueKind::Service => remove_service(item, index, op_dir),
        ResidueKind::ScheduledTask => remove_task(item, index, op_dir),
        _ => (ItemStatus::Failed("Objet système non pris en charge.".into()), None),
    }
}

// --- Services ---------------------------------------------------------------

fn remove_service(item: &RemovalItem, index: usize, op_dir: &Path) -> (ItemStatus, Option<String>) {
    let filename = format!("{index:02}-{}.service.json", crate::appdata::slug(&item.label));
    if !unsafe { journal_service(&item.path, &op_dir.join(&filename)) } {
        return (ItemStatus::Failed("Sauvegarde de la définition du service impossible, retrait annulé.".into()), None);
    }
    match unsafe { delete_service(&item.path) } {
        Ok(()) => (ItemStatus::Removed, Some(filename)),
        Err(e) => (status_from(e), Some(filename)),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ServiceConfig {
    name: String,
    display_name: String,
    binary_path: String,
    service_type: u32,
    start_type: u32,
    error_control: u32,
    start_name: String,
    dependencies: String,
}

unsafe fn journal_service(name: &str, dest: &Path) -> bool {
    let Ok(scm) = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) else {
        return false;
    };
    let wname = wide(name);
    let Ok(svc) = OpenServiceW(scm, PCWSTR(wname.as_ptr()), SERVICE_QUERY_CONFIG) else {
        let _ = CloseServiceHandle(scm);
        return false;
    };
    let mut needed = 0u32;
    let _ = QueryServiceConfigW(svc, None, 0, &mut needed);
    let mut ok = false;
    if needed > 0 {
        let mut store = vec![0u64; (needed as usize).div_ceil(8).max(1)];
        let cfg = store.as_mut_ptr() as *mut QUERY_SERVICE_CONFIGW;
        if QueryServiceConfigW(svc, Some(cfg), needed, &mut needed).is_ok() {
            let c = &*cfg;
            let record = ServiceConfig {
                name: name.to_string(),
                display_name: pwstr(c.lpDisplayName),
                binary_path: pwstr(c.lpBinaryPathName),
                service_type: c.dwServiceType.0,
                start_type: c.dwStartType.0,
                error_control: c.dwErrorControl.0,
                start_name: pwstr(c.lpServiceStartName),
                dependencies: pwstr(c.lpDependencies),
            };
            if let Ok(json) = serde_json::to_vec_pretty(&record) {
                ok = std::fs::write(dest, json).is_ok();
            }
        }
    }
    let _ = CloseServiceHandle(svc);
    let _ = CloseServiceHandle(scm);
    ok
}

unsafe fn delete_service(name: &str) -> Result<(), OpError> {
    let scm = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT).map_err(OpError::from)?;
    let wname = wide(name);
    let svc = match OpenServiceW(scm, PCWSTR(wname.as_ptr()), SERVICE_STOP | DELETE) {
        Ok(s) => s,
        Err(e) => {
            let _ = CloseServiceHandle(scm);
            return Err(OpError::from(e));
        }
    };
    // Arrêt au mieux : un service déjà à l'arrêt renvoie une erreur qu'on ignore.
    let mut status = SERVICE_STATUS::default();
    let _ = ControlService(svc, SERVICE_CONTROL_STOP, &mut status);
    let result = DeleteService(svc);
    let _ = CloseServiceHandle(svc);
    let _ = CloseServiceHandle(scm);
    result.map_err(OpError::from)
}

unsafe fn service_exists(name: &str) -> bool {
    let Ok(scm) = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) else {
        // SCM injoignable : impossible de prouver l'absence — on suppose le
        // service présent, le retrait qui suit portera sa propre erreur.
        return true;
    };
    let wname = wide(name);
    let exists = OpenServiceW(scm, PCWSTR(wname.as_ptr()), SERVICE_QUERY_STATUS)
        .map(|svc| {
            let _ = CloseServiceHandle(svc);
        })
        .is_ok();
    let _ = CloseServiceHandle(scm);
    exists
}

// --- Tâches planifiées ------------------------------------------------------

fn remove_task(item: &RemovalItem, index: usize, op_dir: &Path) -> (ItemStatus, Option<String>) {
    let filename = format!("{index:02}-{}.task.xml", crate::appdata::slug(&item.label));
    if !unsafe { journal_task(&item.path, &op_dir.join(&filename)) } {
        return (ItemStatus::Failed("Sauvegarde de la tâche impossible, retrait annulé.".into()), None);
    }
    match unsafe { delete_task(&item.path) } {
        Ok(()) => (ItemStatus::Removed, Some(filename)),
        Err(e) => (status_from(e), Some(filename)),
    }
}

unsafe fn journal_task(full: &str, dest: &Path) -> bool {
    let Some(service) = task_service() else {
        return false;
    };
    let (folder, leaf) = split_task(full);
    let Ok(f) = service.GetFolder(&BSTR::from(folder.as_str())) else {
        return false;
    };
    let Ok(task) = f.GetTask(&BSTR::from(leaf.as_str())) else {
        return false;
    };
    let Ok(xml) = task.Xml() else {
        return false;
    };
    std::fs::write(dest, xml.to_string()).is_ok()
}

unsafe fn delete_task(full: &str) -> Result<(), OpError> {
    let service = task_service().ok_or_else(|| OpError::other("Planificateur de tâches inaccessible.".into()))?;
    let (folder, leaf) = split_task(full);
    let f = service.GetFolder(&BSTR::from(folder.as_str())).map_err(OpError::from)?;
    f.DeleteTask(&BSTR::from(leaf.as_str()), 0).map_err(OpError::from)
}

unsafe fn task_exists(full: &str) -> bool {
    let Some(service) = task_service() else {
        // Planificateur injoignable : on suppose la tâche présente plutôt que de
        // journaliser « déjà absent » sans l'avoir constaté.
        return true;
    };
    let (folder, leaf) = split_task(full);
    service
        .GetFolder(&BSTR::from(folder.as_str()))
        .and_then(|f| f.GetTask(&BSTR::from(leaf.as_str())))
        .is_ok()
}

unsafe fn task_service() -> Option<ITaskService> {
    let service: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_ALL).ok()?;
    let empty = VARIANT::default();
    service.Connect(&empty, &empty, &empty, &empty).ok()?;
    Some(service)
}

/// `\Dossier\Nom` → (`\Dossier`, `Nom`) ; une tâche à la racine → (`\`, `Nom`).
fn split_task(full: &str) -> (String, String) {
    match full.rfind('\\') {
        Some(0) => ("\\".to_string(), full[1..].to_string()),
        Some(i) => (full[..i].to_string(), full[i + 1..].to_string()),
        None => ("\\".to_string(), full.to_string()),
    }
}

// --- Utilitaires ------------------------------------------------------------

unsafe fn pwstr(p: PWSTR) -> String {
    if p.is_null() {
        String::new()
    } else {
        p.to_string().unwrap_or_default()
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_task_racine_et_sous_dossier() {
        assert_eq!(split_task(r"\Updater"), (r"\".to_string(), "Updater".to_string()));
        assert_eq!(split_task(r"\MonApp\Sync"), (r"\MonApp".to_string(), "Sync".to_string()));
        assert_eq!(split_task("Nu"), (r"\".to_string(), "Nu".to_string()));
    }
}
