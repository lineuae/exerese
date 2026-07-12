//! Le journal des opérations : chaque nettoyage laisse un dossier daté sous
//! `%APPDATA%\exerese\operations\` contenant son manifeste JSON (les items et
//! leur issue) et les .reg de sauvegarde. C'est ce qui rend l'annulation
//! possible et l'historique lisible.

use std::path::Path;

use super::OperationRecord;

const MANIFEST: &str = "manifest.json";

pub fn write(op_dir: &Path, record: &OperationRecord) -> Result<(), String> {
    let json = serde_json::to_vec_pretty(record).map_err(|e| e.to_string())?;
    std::fs::write(op_dir.join(MANIFEST), json).map_err(|e| e.to_string())
}

pub fn read(op_dir: &Path) -> Option<OperationRecord> {
    let bytes = std::fs::read(op_dir.join(MANIFEST)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Les opérations, de la plus récente à la plus ancienne — le préfixe horodaté
/// de l'identifiant se trie tel quel.
pub fn list() -> Result<Vec<OperationRecord>, String> {
    let base = crate::appdata::dir("operations")?;
    let mut records: Vec<OperationRecord> = std::fs::read_dir(&base)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .filter_map(|p| read(&p))
        .collect();
    records.sort_by(|a, b| b.id.cmp(&a.id));
    Ok(records)
}
