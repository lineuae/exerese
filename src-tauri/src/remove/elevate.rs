//! La reprise élevée (phase 5, dernière brique). Un retrait non élevé laisse les
//! items en zone machine (HKLM, Program Files, services) à l'état honnête
//! « droits administrateur requis » — jamais un faux succès. Ce module câble le
//! vrai relais : relancer exérèse élevé et **reprendre** l'opération là où elle
//! s'est arrêtée, sans refaire désinstallation, scan ni sélection.
//!
//! Deux versants. Côté GUI, `relaunch_and_wait` relance l'exécutable avec le
//! verbe « runas » (l'UAC), en lui passant le dossier de l'opération, puis attend
//! sa fin. Côté élevé, `replay` (branche headless `--elevated-op`, hors instance
//! unique) relit le journal, rejoue les seuls items en attente et le réécrit.
//! Le journal est le seul canal entre les deux processus.

use std::path::Path;

use windows::core::PCWSTR;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Com::{
    CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

use super::preflight::{self, Verdict};
use super::restore_point::{self, RestorePoint};
use super::{files, journal, ItemStatus, OperationRecord, RemovalItem};
use crate::scan::Guard;

/// L'argument que la branche headless attend : `--elevated-op <dossier>`.
pub const ELEVATED_OP_FLAG: &str = "--elevated-op";

/// Côté GUI : relance élevée d'exérèse sur une opération, puis attend la fin du
/// processus. Le dossier de l'opération est passé en chemin absolu — l'UAC peut
/// élever vers un compte administrateur distinct, dont le `%APPDATA%` diffère.
pub fn relaunch_and_wait(op_dir: &Path) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("Exécutable introuvable : {e}"))?;
    let exe_w = wide(&exe.to_string_lossy());
    let params_w = wide(&format!("{ELEVATED_OP_FLAG} \"{}\"", op_dir.display()));
    let verb_w = wide("runas");

    // ShellExecuteEx peut déléguer à des extensions shell : COM initialisé d'abord,
    // comme le recommande la doc du verbe « runas ».
    let _com = ComApartment::enter();

    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: PCWSTR(verb_w.as_ptr()),
        lpFile: PCWSTR(exe_w.as_ptr()),
        lpParameters: PCWSTR(params_w.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };

    unsafe { ShellExecuteExW(&mut info) }.map_err(launch_error)?;

    let process = info.hProcess;
    if process.is_invalid() {
        return Err("Le processus administrateur n'a pas démarré.".into());
    }
    let code = unsafe {
        WaitForSingleObject(process, INFINITE);
        let mut code = 0u32;
        let _ = GetExitCodeProcess(process, &mut code);
        let _ = CloseHandle(process);
        code
    };
    if code == 0 {
        Ok(())
    } else {
        Err("Le retrait en administrateur a échoué — le journal de l'opération en garde le détail.".into())
    }
}

/// L'UAC refusé (`ERROR_CANCELLED`) est un choix de l'utilisateur, pas une panne :
/// on le distingue d'un vrai échec de lancement.
fn launch_error(e: windows::core::Error) -> String {
    // HRESULT_FROM_WIN32(ERROR_CANCELLED).
    const CANCELLED: i32 = -2147023673; // 0x800704C7
    if e.code().0 == CANCELLED {
        "Élévation refusée — les éléments en zone machine n'ont pas été retirés.".into()
    } else {
        format!("Relance en administrateur impossible : {}", e.message())
    }
}

/// Côté élevé (headless) : relit le journal, rejoue les seuls items encore en
/// attente d'élévation, puis le réécrit. Rien d'autre n'est touché — les items
/// déjà retirés, ignorés ou refusés gardent leur issue.
pub fn replay(op_dir: &Path) -> Result<OperationRecord, String> {
    let mut record = journal::read(op_dir).ok_or_else(|| "Journal de l'opération introuvable.".to_string())?;

    let inventory = crate::inventory::collect()?;
    let seed = super::seed_from(&record.target);
    let guard = Guard::new(&seed, &inventory);

    // Point de restauration demandé mais refusé au premier passage : maintenant
    // qu'on est élevé, on l'honore, en bracketant le rejeu.
    let rp = if record.restore_point == restore_point::ACCESS_DENIED_REASON {
        restore_point::begin(&format!("exérèse — {}", record.target.name))
    } else {
        RestorePoint::Skipped(record.restore_point.clone())
    };

    let recycler = files::Recycler::new();
    for (index, item) in record.items.iter_mut().enumerate() {
        if item.status != ItemStatus::NeedsElevation {
            continue;
        }
        let removal = RemovalItem::from_outcome(item);
        let (status, backup) = match preflight::check(&removal, &guard) {
            Verdict::Skip(reason) => (ItemStatus::Skipped(reason), None),
            Verdict::Refuse(reason) => (ItemStatus::Refused(reason), None),
            Verdict::Clear => super::act(&removal, index, op_dir, &recycler),
        };
        item.backup = backup;
        // Élevé et pourtant refusé : plus d'élévation à offrir, c'est un échec net.
        item.status = match status {
            ItemStatus::NeedsElevation => ItemStatus::Failed("Droits refusés malgré l'élévation.".into()),
            other => other,
        };
    }

    // Certains dossiers (et clés d'éditeur) en zone machine ne se vident qu'après
    // ce rejeu : une seconde passe des parents devenus vides les emporte à leur tour.
    let empties = super::sweep_empty_parents_collect(&record.items, &guard, &recycler);
    record.items.extend(empties);
    let reg_empties =
        super::sweep_empty_registry_parents(&record.items, &guard, op_dir, record.items.len());
    record.items.extend(reg_empties);

    record.restore_point = match rp {
        RestorePoint::Created(sequence) => {
            restore_point::end(sequence);
            "créé".to_string()
        }
        RestorePoint::Skipped(reason) => reason,
    };

    journal::write(op_dir, &record)?;
    Ok(record)
}

/// Garde l'apartment COM le temps d'un `ShellExecuteEx`. Chaque appel réussi à
/// `CoInitializeEx` (S_OK comme S_FALSE) se solde par un `CoUninitialize`.
struct ComApartment {
    owned: bool,
}

impl ComApartment {
    fn enter() -> ComApartment {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        ComApartment { owned: hr.is_ok() }
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.owned {
            unsafe { CoUninitialize() };
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
