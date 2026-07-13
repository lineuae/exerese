//! Point de restauration système, best-effort et facultatif. Il exige les
//! droits administrateur et une protection système active ; souvent l'un ou
//! l'autre manque, ou la création est bridée (un point par 24 h). Dans tous ces
//! cas on dégrade proprement : le retrait continue, le journal note pourquoi le
//! point n'a pas été pris.

use windows::Win32::System::Restore::{
    SRSetRestorePointW, RESTOREPOINTINFOW, RESTOREPOINTINFO_EVENT_TYPE, RESTOREPOINTINFO_TYPE,
    STATEMGRSTATUS,
};

const BEGIN_SYSTEM_CHANGE: RESTOREPOINTINFO_EVENT_TYPE = RESTOREPOINTINFO_EVENT_TYPE(100);
const END_SYSTEM_CHANGE: RESTOREPOINTINFO_EVENT_TYPE = RESTOREPOINTINFO_EVENT_TYPE(101);
const APPLICATION_UNINSTALL: RESTOREPOINTINFO_TYPE = RESTOREPOINTINFO_TYPE(1);
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_SERVICE_DISABLED: u32 = 1058;

/// Le motif exact noté au journal quand le point a été demandé mais refusé faute
/// de droits — le seul cas qu'une reprise élevée peut encore honorer (source
/// unique, relue par `remove::elevate`).
pub const ACCESS_DENIED_REASON: &str = "droits administrateur requis";

pub enum RestorePoint {
    /// Ouvert : garde le numéro de séquence pour le refermer après coup.
    Created(i64),
    /// Non pris — la raison, lisible, va au journal.
    Skipped(String),
}

/// Ouvre un point de restauration autour du nettoyage. À refermer par `end`.
pub fn begin(description: &str) -> RestorePoint {
    let mut description_buf = [0u16; 256];
    write_description(&mut description_buf, description);
    let info = RESTOREPOINTINFOW {
        dwEventType: BEGIN_SYSTEM_CHANGE,
        dwRestorePtType: APPLICATION_UNINSTALL,
        llSequenceNumber: 0,
        szDescription: description_buf,
    };

    let mut status = STATEMGRSTATUS::default();
    let ok = unsafe { SRSetRestorePointW(&info, &mut status) };
    if ok.as_bool() {
        RestorePoint::Created(status.llSequenceNumber)
    } else {
        RestorePoint::Skipped(reason(status.nStatus.0))
    }
}

/// Referme le point ouvert par `begin`. Best-effort : un échec ici n'annule pas
/// le nettoyage déjà journalisé.
pub fn end(sequence: i64) {
    let info = RESTOREPOINTINFOW {
        dwEventType: END_SYSTEM_CHANGE,
        dwRestorePtType: APPLICATION_UNINSTALL,
        llSequenceNumber: sequence,
        szDescription: [0u16; 256],
    };
    let mut status = STATEMGRSTATUS::default();
    unsafe {
        let _ = SRSetRestorePointW(&info, &mut status);
    }
}

fn reason(status: u32) -> String {
    match status {
        ERROR_ACCESS_DENIED => ACCESS_DENIED_REASON.into(),
        ERROR_SERVICE_DISABLED => "protection système désactivée".into(),
        other => format!("indisponible (code {other})"),
    }
}

fn write_description(buf: &mut [u16; 256], text: &str) {
    for (slot, unit) in buf.iter_mut().zip(text.encode_utf16().take(255)) {
        *slot = unit;
    }
}
