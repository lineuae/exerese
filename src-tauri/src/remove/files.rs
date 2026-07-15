//! Le retrait des fichiers, dossiers et raccourcis — toujours à la corbeille,
//! jamais de suppression définitive (PROJECT.md § réversibilité). Une opération
//! IFileOperation par item, pour un verdict propre item par item : la vérité
//! terrain est la disparition du chemin après coup, pas le HRESULT (qui, sous
//! FOF_NOERRORUI, peut rester S_OK malgré un échec partiel).

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows::core::PCWSTR;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::{
    FileOperation, IFileOperation, IShellItem, SHCreateItemFromParsingName, FOF_NOCONFIRMATION,
    FOF_NOERRORUI, FOF_SILENT, FOFX_RECYCLEONDELETE, FOF_ALLOWUNDO,
};

use super::OpError;

/// Garde l'initialisation COM le temps d'une session de retrait (le tout tourne
/// sur un seul thread bloquant). Chaque retrait crée sa propre IFileOperation.
pub struct Recycler {
    co_initialized: bool,
}

impl Recycler {
    pub fn new() -> Recycler {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        Recycler { co_initialized: hr.is_ok() }
    }

    /// Envoie un chemin à la corbeille. Idempotent : un chemin déjà absent est
    /// un succès. L'échec (chemin toujours là) porte sa raison — droits requis
    /// ou fichier verrouillé — quand le système la donne.
    pub fn recycle(&self, path: &str) -> Result<(), OpError> {
        if !exists(path) {
            return Ok(());
        }
        let attempt = unsafe { self.send_to_bin(path) };
        if !exists(path) {
            return Ok(());
        }
        // Le chemin est toujours là : l'opération a échoué. Sous FOF_NOERRORUI le
        // HRESULT peut rester S_OK malgré un refus de droits — on ne peut donc pas
        // s'y fier seul. On sonde l'écriture là où la suppression l'exige : un refus
        // signe une zone machine (Program Files, ProgramData…) que l'élévation
        // lèvera, d'où « droits requis » (qui ouvre la reprise en administrateur)
        // plutôt qu'un échec net. Tout le reste (fichier verrouillé…) reste un échec.
        match attempt {
            Err(e) if e.access_denied => Err(OpError::denied()),
            _ if denied_here(path) => Err(OpError::denied()),
            Err(e) => Err(e),
            Ok(()) => Err(OpError::other("le retrait à la corbeille a échoué.".into())),
        }
    }

    unsafe fn send_to_bin(&self, path: &str) -> Result<(), OpError> {
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        op.SetOperationFlags(
            FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI | FOFX_RECYCLEONDELETE,
        )?;
        let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(wide(path).as_ptr()), None)?;
        op.DeleteItem(&item, None)?;
        op.PerformOperations()?;
        Ok(())
    }
}

impl Drop for Recycler {
    fn drop(&mut self) {
        if self.co_initialized {
            unsafe { CoUninitialize() };
        }
    }
}

/// Présence sur disque sans suivre un lien : une jonction compte pour
/// elle-même, on ne teste jamais l'existence de sa cible (piège 12).
pub fn exists(path: &str) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// Un échec de retrait tient-il à un refus de droits (→ élévation) plutôt qu'à un
/// verrou ? On sonde l'écriture là où retirer l'exige : le dossier parent (retirer
/// l'entrée) et, pour un dossier, son intérieur (le vider). Un refus d'écriture
/// signe une zone protégée que l'élévation lèvera.
fn denied_here(path: &str) -> bool {
    let target = Path::new(path);
    if target.parent().is_some_and(write_denied) {
        return true;
    }
    let is_dir = std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir());
    is_dir && write_denied(target)
}

/// Crée puis retire un fichier témoin dans `dir`. Seul un refus de droits compte
/// (zone protégée) ; un succès — ou tout autre échec — n'en est pas un.
fn write_denied(dir: &Path) -> bool {
    let probe = dir.join(format!("~exerese-probe-{}.tmp", std::process::id()));
    match std::fs::File::create(&probe) {
        Ok(file) => {
            drop(file);
            let _ = std::fs::remove_file(&probe);
            false
        }
        Err(e) => e.kind() == std::io::ErrorKind::PermissionDenied,
    }
}

fn wide(path: &str) -> Vec<u16> {
    Path::new(path).as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    /// Le discriminant du gap 1 : distinguer un dossier inscriptible (échec net
    /// éventuel) d'une zone où l'écriture est refusée (élévation requise). La
    /// moitié « refusée » repose sur une ACE deny — qui prime même en
    /// administrateur —, ignorée proprement si l'environnement ne la pose pas.
    #[test]
    fn denied_here_distingue_inscriptible_et_protege() {
        let pid = std::process::id();

        let ok = std::env::temp_dir().join(format!("exerese-writable-{pid}"));
        std::fs::create_dir_all(&ok).unwrap();
        assert!(!denied_here(&ok.join("item").to_string_lossy()), "temp inscriptible : pas un refus");
        std::fs::remove_dir_all(&ok).ok();

        let user = std::env::var("USERNAME").unwrap_or_default();
        if user.is_empty() {
            println!("USERNAME absent — moitié protégée ignorée");
            return;
        }
        let locked = std::env::temp_dir().join(format!("exerese-denied-{pid}"));
        std::fs::create_dir_all(&locked).unwrap();
        let set = Command::new("icacls")
            .arg(&locked)
            .args(["/deny", &format!("{user}:(WD)")])
            .output()
            .is_ok_and(|o| o.status.success());
        let really_blocked = std::fs::File::create(locked.join("probe.tmp")).is_err();
        if set && really_blocked {
            assert!(denied_here(&locked.join("item").to_string_lossy()), "zone refusée : un refus de droits");
        } else {
            println!("deny ACL indisponible — moitié protégée ignorée");
        }
        let _ = Command::new("icacls").arg(&locked).args(["/remove:d", &user]).output();
        std::fs::remove_dir_all(&locked).ok();
    }
}
