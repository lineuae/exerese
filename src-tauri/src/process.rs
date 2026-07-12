//! Les processus qui tournent depuis un dossier — ce que la revue (phase 4) doit
//! savoir avant de proposer un nettoyage : un exécutable encore ouvert verrouille
//! ses fichiers (piège 8). L'énumération reprend l'approche de winglass — le
//! chemin réel résolu par processus (`OpenProcess` + `QueryFullProcessImageNameW`),
//! jamais deviné depuis le nom. La fermeture est propre d'abord (WM_CLOSE aux
//! fenêtres), forcée seulement sur demande explicite.

use serde::Serialize;

use windows::core::{BOOL, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, TerminateProcess,
    PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE,
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunningProcess {
    pub pid: u32,
    pub name: String,
    pub exe_path: String,
}

/// Les processus dont l'exécutable vit sous `dir`. On résout le vrai chemin de
/// chaque processus puis on ne garde que ceux réellement dans le dossier visé,
/// en comparant des chemins normalisés — notre propre processus est exclu.
pub fn find_in_dir(dir: &str) -> Vec<RunningProcess> {
    let prefix = normalize(dir);
    if prefix.is_empty() {
        return Vec::new();
    }
    let me = unsafe { GetCurrentProcessId() };

    let mut found = Vec::new();
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return found;
        };
        let mut entry =
            PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        if Process32FirstW(snapshot, &mut entry).is_ok() {
            loop {
                let pid = entry.th32ProcessID;
                if pid != me && pid != 0 {
                    if let Some(path) = image_path(pid) {
                        if under(&normalize(&path), &prefix) {
                            found.push(RunningProcess { pid, name: file_name(&path), exe_path: path });
                        }
                    }
                }
                if Process32NextW(snapshot, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snapshot);
    }
    found.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.pid.cmp(&b.pid)));
    found
}

/// Ferme un processus : proprement (WM_CLOSE à ses fenêtres) par défaut, de
/// force (`TerminateProcess`) seulement si l'appelant le demande. Le front
/// re-scanne ensuite pour refléter la réalité plutôt que de croire un retour.
pub fn close(pid: u32, force: bool) -> Result<(), String> {
    if force {
        terminate(pid)
    } else {
        request_close(pid)
    }
}

struct CloseCtx {
    pid: u32,
    posted: bool,
}

fn request_close(pid: u32) -> Result<(), String> {
    let mut ctx = CloseCtx { pid, posted: false };
    unsafe {
        let _ = EnumWindows(Some(post_close), LPARAM(&mut ctx as *mut CloseCtx as isize));
    }
    if ctx.posted {
        Ok(())
    } else {
        Err("Ce processus n'a pas de fenêtre à fermer — utilisez la fermeture forcée.".to_string())
    }
}

unsafe extern "system" fn post_close(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = &mut *(lparam.0 as *mut CloseCtx);
    let mut owner = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut owner));
    if owner == ctx.pid && IsWindowVisible(hwnd).as_bool() {
        let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        ctx.posted = true;
    }
    BOOL(1)
}

fn terminate(pid: u32) -> Result<(), String> {
    unsafe {
        let handle = OpenProcess(PROCESS_TERMINATE, false, pid)
            .map_err(|_| "Accès refusé — ce processus demande des droits supplémentaires.".to_string())?;
        let res = TerminateProcess(handle, 1);
        let _ = CloseHandle(handle);
        res.map_err(|e| format!("Fermeture impossible ({}).", e.code().0))
    }
}

fn image_path(pid: u32) -> Option<String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 32768];
        let mut size = buf.len() as u32;
        let res =
            QueryFullProcessImageNameW(handle, PROCESS_NAME_FORMAT(0), PWSTR(buf.as_mut_ptr()), &mut size);
        let _ = CloseHandle(handle);
        res.ok()?;
        Some(String::from_utf16_lossy(&buf[..size as usize]))
    }
}

fn file_name(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string())
}

fn normalize(path: &str) -> String {
    path.trim().to_lowercase().replace('/', "\\").trim_end_matches('\\').to_string()
}

fn under(path: &str, prefix: &str) -> bool {
    path == prefix || path.starts_with(&format!("{prefix}\\"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dossier_inexistant_ou_vide_ne_matche_rien() {
        let _serial = crate::testlock::serial();
        assert!(find_in_dir(r"C:\__exerese_dossier_absent__").is_empty());
        assert!(find_in_dir("").is_empty());
    }

    /// L'énumération tourne pour de vrai (Toolhelp + résolution du chemin par
    /// processus) et le filtre tient : tout ce qui remonte vit réellement sous
    /// le dossier demandé, jamais notre propre processus.
    #[test]
    fn le_filtre_ne_laisse_passer_que_le_dossier_vise() {
        let _serial = crate::testlock::serial();
        let dir = r"C:\Windows\System32";
        let prefix = normalize(dir);
        let me = unsafe { GetCurrentProcessId() };
        for p in find_in_dir(dir) {
            assert!(under(&normalize(&p.exe_path), &prefix), "{} hors de {dir}", p.exe_path);
            assert_ne!(p.pid, me);
        }
    }
}
