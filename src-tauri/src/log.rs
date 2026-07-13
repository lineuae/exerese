//! Journal de diagnostic append-only sous `%APPDATA%\exerese\logs\`, un fichier
//! par jour. À ne pas confondre avec les journaux d'opération (`operations\`, qui
//! pilotent l'annulation, item par item) : ici, une trace lisible du déroulé —
//! lancement, retraits, annulations, élévations — pour comprendre après coup ce
//! qui s'est passé quand une machine se comporte mal.
//!
//! Best-effort par principe : journaliser ne doit jamais faire échouer une
//! action, donc toute erreur d'écriture est avalée en silence.

use std::io::Write;
use std::path::PathBuf;

pub fn dir() -> Result<PathBuf, String> {
    crate::appdata::dir("logs")
}

/// Ajoute une ligne horodatée au fichier du jour. Silencieux en cas d'échec.
pub fn line(message: &str) {
    let Ok(dir) = dir() else {
        return;
    };
    let (iso, compact) = crate::appdata::local_now();
    let file = dir.join(format!("exerese-{}.log", &compact[..8]));
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(file) {
        let _ = writeln!(f, "{iso}  {message}");
    }
}
