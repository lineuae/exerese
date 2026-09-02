//! Marque de premier lancement — l'accusé de lecture du panneau de confiance.
//!
//! Un seul fait persistant : l'utilisateur a-t-il vu, une fois, les garanties du
//! produit et la marche à suivre pour vérifier le binaire. Rangé à part des
//! réglages : ce n'est pas une préférence qu'on rouvre, mais un état posé une
//! fois. Présence du fichier = panneau acquitté.

fn path() -> Result<std::path::PathBuf, String> {
    Ok(crate::appdata::base()?.join("trust.json"))
}

/// Vrai au tout premier lancement, tant que le panneau de confiance n'a pas été
/// acquitté. Un échec d'accès retombe sur « rien à montrer » : mieux vaut ne pas
/// intercepter le lancement que risquer de le bloquer sur une modale.
#[tauri::command]
pub fn trust_pending() -> bool {
    path().map(|p| !p.exists()).unwrap_or(false)
}

/// Acquitte le panneau : posé une fois, il ne reparaît plus. On garde
/// l'horodatage — savoir quand les garanties ont été présentées ne coûte rien.
#[tauri::command]
pub fn acknowledge_trust() -> Result<(), String> {
    let (iso, _) = crate::appdata::local_now();
    let body = format!("{{\n  \"acknowledgedAt\": \"{iso}\"\n}}\n");
    std::fs::write(path()?, body).map_err(|e| format!("Écriture de la marque de confiance : {e}"))
}
