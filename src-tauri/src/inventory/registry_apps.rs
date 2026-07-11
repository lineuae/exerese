use std::collections::HashSet;

use super::{IconSource, Origin, Program, Scope};
use crate::registry::{Key, View, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
const UNINSTALL_WOW: &str = r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall";

pub fn collect() -> Vec<Program> {
    let roots = [
        (HKEY_LOCAL_MACHINE, UNINSTALL, View::Force64, Scope::Machine, r"HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall"),
        (HKEY_LOCAL_MACHINE, UNINSTALL, View::Force32, Scope::Machine, r"HKEY_LOCAL_MACHINE\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall"),
        (HKEY_CURRENT_USER, UNINSTALL, View::Default, Scope::User, r"HKEY_CURRENT_USER\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall"),
        (HKEY_CURRENT_USER, UNINSTALL_WOW, View::Default, Scope::User, r"HKEY_CURRENT_USER\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall"),
    ];

    let mut programs = Vec::new();
    let mut seen = HashSet::new();

    for (root, path, view, scope, display_root) in roots {
        let Some(key) = Key::open(root, path, view) else {
            continue;
        };
        for name in key.subkey_names() {
            let Some(sub) = key.open_sub(&name) else {
                continue;
            };
            if let Some(program) = read_entry(&sub, &name, scope, display_root) {
                let identity = (
                    program.name.to_lowercase(),
                    program.version.clone().unwrap_or_default(),
                    program
                        .uninstall_string
                        .as_deref()
                        .unwrap_or_default()
                        .to_lowercase(),
                );
                if seen.insert(identity) {
                    programs.push(program);
                }
            }
        }
    }
    programs
}

fn read_entry(key: &Key, subkey: &str, scope: Scope, display_root: &str) -> Option<Program> {
    let name = key.string("DisplayName")?;
    if key.dword("SystemComponent") == Some(1) {
        return None;
    }
    // ParentKeyName et ReleaseType signalent les patchs et mises à jour, pas
    // des programmes : Réglages > Applications les masque aussi.
    if key.string("ParentKeyName").is_some() {
        return None;
    }
    if let Some(kind) = key.string("ReleaseType") {
        if matches!(
            kind.as_str(),
            "Security Update" | "Update Rollup" | "Hotfix" | "Service Pack"
        ) {
            return None;
        }
    }
    if is_kb_number(&name) {
        return None;
    }

    let uninstall_string = key.string("UninstallString");
    let quiet_uninstall_string = key.string("QuietUninstallString");
    let is_msi = key.dword("WindowsInstaller") == Some(1)
        || uninstall_string
            .as_deref()
            .is_some_and(|s| s.to_lowercase().contains("msiexec"));

    let display_icon = key.string("DisplayIcon");
    let icon = display_icon.as_deref().and_then(parse_icon_spec);

    Some(Program {
        id: format!(r"{display_root}\{subkey}"),
        name,
        version: key.string("DisplayVersion"),
        publisher: key.string("Publisher"),
        installed_on: key.string("InstallDate").as_deref().and_then(parse_install_date),
        size_bytes: key.dword("EstimatedSize").map(|kb| kb as u64 * 1024),
        origin: if is_msi { Origin::Msi } else { Origin::Exe },
        scope,
        install_dir: key.string("InstallLocation"),
        install_dir_source: None,
        uninstall_string,
        quiet_uninstall_string,
        registry_key: Some(format!(r"{display_root}\{subkey}")),
        package_full_name: None,
        orphan: false,
        icon,
    })
}

fn is_kb_number(name: &str) -> bool {
    name.strip_prefix("KB")
        .is_some_and(|rest| rest.len() >= 6 && rest.chars().all(|c| c.is_ascii_digit()))
}

fn parse_install_date(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.len() == 8 && raw.chars().all(|c| c.is_ascii_digit()) {
        return Some(format!("{}-{}-{}", &raw[..4], &raw[4..6], &raw[6..8]));
    }
    None
}

/// DisplayIcon vaut « chemin » ou « chemin,index », parfois entre guillemets.
pub fn parse_icon_spec(spec: &str) -> Option<IconSource> {
    let spec = crate::registry::expand_env(spec.trim().trim_matches('"'));
    if spec.is_empty() {
        return None;
    }
    let (path, index) = match spec.rsplit_once(',') {
        Some((path, idx)) => match idx.trim().parse::<i32>() {
            Ok(index) => (path.trim().trim_matches('"').to_string(), index),
            Err(_) => (spec.clone(), 0),
        },
        None => (spec.clone(), 0),
    };
    if path.is_empty() {
        return None;
    }
    Some(IconSource::File { path, index })
}
