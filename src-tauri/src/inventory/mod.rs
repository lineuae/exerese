mod registry_apps;
mod resolve;
mod store_apps;

pub mod icons;

pub use resolve::{is_msiexec, parse_command_exe};

use serde::{Deserialize, Serialize};

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Program {
    pub id: String,
    pub name: String,
    pub version: Option<String>,
    pub publisher: Option<String>,
    /// Date ISO (aaaa-mm-jj) quand la source est propre, sinon rien.
    pub installed_on: Option<String>,
    pub size_bytes: Option<u64>,
    pub origin: Origin,
    pub scope: Scope,
    pub install_dir: Option<String>,
    pub install_dir_source: Option<LocationSource>,
    pub uninstall_string: Option<String>,
    pub quiet_uninstall_string: Option<String>,
    pub registry_key: Option<String>,
    pub package_full_name: Option<String>,
    pub orphan: bool,
    pub icon: Option<IconSource>,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    Msi,
    Exe,
    Store,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    Machine,
    User,
}

#[derive(Serialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum LocationSource {
    InstallLocation,
    DisplayIcon,
    UninstallString,
    MsiDatabase,
    AppPaths,
    Shortcut,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum IconSource {
    File { path: String, index: i32 },
    Package { full_name: String },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Inventory {
    pub programs: Vec<Program>,
    pub warnings: Vec<String>,
}

pub fn collect() -> Result<Inventory, String> {
    let mut warnings = Vec::new();
    let mut programs = registry_apps::collect();

    let mut resolver = resolve::Resolver::new();
    for program in &mut programs {
        resolver.resolve(program);
    }

    match store_apps::collect() {
        Ok(store) => programs.extend(store),
        Err(e) => warnings.push(format!("Apps du Store non inventoriées : {e}")),
    }

    programs.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(Inventory { programs, warnings })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Inventaire réel de la machine : imprime le rapport pour croisement
    /// manuel avec Réglages > Applications (cargo test -- --nocapture).
    #[test]
    #[ignore = "harnais d'inspection : inventaire réel de la machine — cargo test -- --ignored"]
    fn rapport_inventaire() {
        let _serial = crate::testlock::serial();
        let inventory = collect().expect("l'inventaire ne doit pas échouer");
        let programs = &inventory.programs;
        assert!(!programs.is_empty());

        let json = serde_json::to_string(&inventory).expect("sérialisation IPC");
        assert!(json.contains("\"installDirSource\""));
        assert!(json.contains("\"sizeBytes\""));

        let of_origin = |o: Origin| programs.iter().filter(|p| p.origin == o).count();
        let registry: Vec<_> = programs.iter().filter(|p| p.origin != Origin::Store).collect();
        let source_count = |s: LocationSource| {
            registry.iter().filter(|p| p.install_dir_source == Some(s)).count()
        };

        println!("total {} | msi {} | exe {} | store {}", programs.len(),
            of_origin(Origin::Msi), of_origin(Origin::Exe), of_origin(Origin::Store));
        println!(
            "registre {} → installLocation {} | displayIcon {} | uninstaller {} | msi {} | appPaths {} | raccourci {} | non résolus {}",
            registry.len(),
            source_count(LocationSource::InstallLocation),
            source_count(LocationSource::DisplayIcon),
            source_count(LocationSource::UninstallString),
            source_count(LocationSource::MsiDatabase),
            source_count(LocationSource::AppPaths),
            source_count(LocationSource::Shortcut),
            registry.iter().filter(|p| p.install_dir.is_none()).count(),
        );
        println!("orphelins : {}", programs.iter().filter(|p| p.orphan).count());
        let with_icon = programs.iter().filter(|p| p.icon.is_some()).count();
        println!(
            "icônes : {} / {} programmes ont une source ({} sans)",
            with_icon,
            programs.len(),
            programs.len() - with_icon
        );
        println!("--- sans source d'icône ---");
        for p in programs.iter().filter(|p| p.icon.is_none()) {
            println!(
                "  {} | {:?} | dir {}",
                p.name,
                p.origin as u8,
                p.install_dir.as_deref().unwrap_or("-")
            );
        }
        for warning in &inventory.warnings {
            println!("avertissement : {warning}");
        }
        println!("--- registre non résolus ---");
        for p in registry.iter().filter(|p| p.install_dir.is_none()) {
            println!("  {} [{}]", p.name, p.uninstall_string.as_deref().unwrap_or("-"));
        }
        println!("--- échantillon ---");
        for needle in ["visual studio code", "discord", "7-zip", "steam"] {
            for p in programs.iter().filter(|p| p.name.to_lowercase().contains(needle)) {
                println!(
                    "  {} | {:?} | dir {} (via {:?}) | orphelin {}",
                    p.name,
                    p.scope as u8,
                    p.install_dir.as_deref().unwrap_or("-"),
                    p.install_dir_source.map(|s| s as u8),
                    p.orphan
                );
            }
        }
    }
}
