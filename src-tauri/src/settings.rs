//! Préférences persistées dans `%APPDATA%\exerese\settings.json`.
//!
//! Volontairement minimal : deux réglages qui pilotent des choix *par défaut*,
//! jamais une décision prise à la place de l'utilisateur au moment d'agir. La
//! présélection au retrait reste régie par le modèle de sécurité, pas d'ici.

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// Cocher d'avance la création d'un point de restauration dans la
    /// confirmation de retrait. Décoché par défaut : Windows le throttle souvent,
    /// mieux vaut un choix conscient qu'une fausse promesse.
    pub restore_point_default: bool,
    /// Inclure la catégorie cosmétique « traces d'exécution » (MuiCache,
    /// UserAssist, compatibilité) dans les analyses. Activé par défaut.
    pub scan_traces: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { restore_point_default: false, scan_traces: true }
    }
}

fn path() -> Result<std::path::PathBuf, String> {
    Ok(crate::appdata::base()?.join("settings.json"))
}

/// Lecture tolérante : tout échec (fichier absent, JSON abîmé) retombe sur les
/// défauts, et un champ neuf manquant est comblé par `#[serde(default)]`.
pub fn load() -> Settings {
    path()
        .ok()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

#[tauri::command]
pub fn get_settings() -> Settings {
    load()
}

#[tauri::command]
pub fn set_settings(settings: Settings) -> Result<(), String> {
    let json = serde_json::to_string_pretty(&settings).map_err(|e| e.to_string())?;
    std::fs::write(path()?, json).map_err(|e| format!("Écriture des réglages : {e}"))
}
