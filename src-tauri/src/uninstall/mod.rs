mod launch;
mod snapshot;

pub use snapshot::UninstallSnapshot;

use serde::{Deserialize, Serialize};
use windows::core::HSTRING;
use windows::Management::Deployment::PackageManager;

use crate::inventory::{Origin, Scope};
use crate::registry::{Key, View};

/// Le programme tel que l'inventaire l'a vu, renvoyé pour être désinstallé.
/// Sous-ensemble désérialisable de `Program` (les champs superflus du pont
/// sont ignorés).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UninstallRequest {
    pub name: String,
    pub publisher: Option<String>,
    pub version: Option<String>,
    pub origin: Origin,
    pub scope: Scope,
    pub install_dir: Option<String>,
    pub size_bytes: Option<u64>,
    pub installed_on: Option<String>,
    pub registry_key: Option<String>,
    pub uninstall_string: Option<String>,
    pub quiet_uninstall_string: Option<String>,
    pub package_full_name: Option<String>,
    #[serde(default)]
    pub orphan: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemovalProbe {
    pub registry_key: Option<String>,
    pub package_full_name: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UninstallStart {
    pub kind: UninstallKind,
    pub snapshot: UninstallSnapshot,
    pub snapshot_path: Option<String>,
    pub launched_command: String,
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
pub enum UninstallKind {
    /// Désinstalleur lancé ; suivre la disparition de la clé.
    Watch,
    /// Retrait déjà accompli (paquet Store).
    Completed,
}

pub fn start(req: UninstallRequest) -> Result<UninstallStart, String> {
    if req.orphan {
        return Err(
            "Le désinstalleur est introuvable — le retrait forcé arrivera dans une prochaine version."
                .to_string(),
        );
    }

    // L'instantané d'abord, toujours : la clé meurt avec le désinstalleur.
    let (iso, compact) = crate::appdata::local_now();
    let snapshot = snapshot::capture(&req, iso);

    let launched = launch::run(&req, snapshot.product_code.as_deref())?;

    // Persisté seulement après un lancement réussi : un snapshot sur disque
    // signifie qu'une désinstallation a bien commencé. L'échec d'écriture ne
    // doit pas masquer le succès du lancement — l'instantané voyage aussi en
    // mémoire jusqu'à l'écran de suivi.
    let snapshot_path = persist(&snapshot, &compact).ok();

    let (kind, launched_command) = match launched {
        launch::Launched::Watch { command } => (UninstallKind::Watch, command),
        launch::Launched::Completed { command } => (UninstallKind::Completed, command),
    };
    Ok(UninstallStart { kind, snapshot, snapshot_path, launched_command })
}

/// La désinstallation est terminée quand la clé Uninstall a disparu (piège 3 :
/// jamais l'exit du process), ou quand le paquet Store n'est plus enregistré.
pub fn is_removed(probe: &RemovalProbe) -> bool {
    if let Some(key) = &probe.registry_key {
        return registry_gone(key);
    }
    if let Some(full_name) = &probe.package_full_name {
        return store_gone(full_name);
    }
    false
}

fn registry_gone(display: &str) -> bool {
    let Some((root, subpath)) = crate::registry::split_display(display) else {
        return false;
    };
    // Le chemin porte déjà WOW6432Node explicitement là où il le faut ; la vue
    // 64 bits tombe donc sur la clé physique exacte, quelle que soit l'origine.
    Key::open(root, subpath, View::Force64).is_none()
}

fn store_gone(full_name: &str) -> bool {
    let Ok(manager) = PackageManager::new() else {
        return false;
    };
    manager
        .FindPackageByUserSecurityIdPackageFullName(&HSTRING::new(), &HSTRING::from(full_name))
        .is_err()
}

fn persist(snapshot: &UninstallSnapshot, compact: &str) -> Result<String, String> {
    let dir = crate::appdata::dir("snapshots")?;
    let file = dir.join(format!("{compact}-{}.json", crate::appdata::slug(&snapshot.name)));
    let json = serde_json::to_vec_pretty(snapshot).map_err(|e| e.to_string())?;
    std::fs::write(&file, json).map_err(|e| e.to_string())?;
    Ok(file.to_string_lossy().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Construit un instantané pour un vrai programme installé, sans rien
    /// lancer ni écrire : vérifie que la capture des exe et raccourcis tourne
    /// sur des chemins réels (cargo test -- --nocapture).
    #[test]
    fn instantane_lecture_seule() {
        let _serial = crate::testlock::serial();
        let inventory = crate::inventory::collect().expect("inventaire");
        let target = inventory
            .programs
            .iter()
            .find(|p| p.origin != Origin::Store && !p.orphan && p.install_dir.is_some());
        let Some(program) = target else {
            println!("aucun programme résolu à photographier");
            return;
        };

        let req = UninstallRequest {
            name: program.name.clone(),
            publisher: program.publisher.clone(),
            version: program.version.clone(),
            origin: program.origin,
            scope: program.scope,
            install_dir: program.install_dir.clone(),
            size_bytes: program.size_bytes,
            installed_on: program.installed_on.clone(),
            registry_key: program.registry_key.clone(),
            uninstall_string: program.uninstall_string.clone(),
            quiet_uninstall_string: program.quiet_uninstall_string.clone(),
            package_full_name: program.package_full_name.clone(),
            orphan: program.orphan,
        };
        let snapshot = snapshot::capture(&req, "test".to_string());

        assert_eq!(snapshot.name, program.name);
        assert!(!snapshot.flat_name.is_empty());
        println!(
            "instantané « {} » : {} exe, {} raccourci(s), guid {:?}, dir {:?}",
            snapshot.name,
            snapshot.executables.len(),
            snapshot.shortcuts.len(),
            snapshot.product_code,
            snapshot.install_dir,
        );
    }
}
