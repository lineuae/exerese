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
        Err(attempt.err().unwrap_or_else(|| OpError::other("le retrait à la corbeille a échoué.".into())))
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

fn wide(path: &str) -> Vec<u16> {
    Path::new(path).as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}
