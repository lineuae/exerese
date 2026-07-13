use std::path::{Path, PathBuf};

use windows::Win32::System::SystemInformation::GetLocalTime;

/// La racine `%APPDATA%\exerese`, créée au besoin — pour les fichiers qui vivent
/// à la racine (réglages, état de fenêtre) plutôt que dans un sous-dossier.
pub fn base() -> Result<PathBuf, String> {
    let root = std::env::var("APPDATA").map_err(|_| "APPDATA introuvable.".to_string())?;
    let dir = Path::new(&root).join("exerese");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

/// Un sous-dossier de `%APPDATA%\exerese`, créé au besoin. C'est là que vivent
/// les instantanés (phase 2), les rapports de scan (phase 3) et les journaux
/// d'opération (phase 5) — un seul endroit qui décide de la disposition.
pub fn dir(sub: &str) -> Result<PathBuf, String> {
    let dir = base()?.join(sub);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

/// L'heure locale sous deux formes : ISO pour l'horodatage lisible d'un fichier,
/// compacte pour préfixer son nom (triable, sans caractère interdit).
pub fn local_now() -> (String, String) {
    let st = unsafe { GetLocalTime() };
    let iso = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
    );
    let compact = format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
    );
    (iso, compact)
}

/// Nom de programme réduit à un fragment de nom de fichier sûr.
pub fn slug(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
        .collect();
    let cleaned: String = cleaned.trim_matches('-').chars().take(48).collect();
    if cleaned.is_empty() {
        "programme".to_string()
    } else {
        cleaned
    }
}
