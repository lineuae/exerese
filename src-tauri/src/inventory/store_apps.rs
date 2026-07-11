use windows::core::HSTRING;
use windows::Foundation::DateTime;
use windows::Management::Deployment::PackageManager;
use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::Time::FileTimeToSystemTime;

use super::{IconSource, LocationSource, Origin, Program, Scope};

pub fn collect() -> Result<Vec<Program>, String> {
    let manager = PackageManager::new().map_err(|e| e.message())?;
    let packages = manager
        .FindPackagesByUserSecurityId(&HSTRING::new())
        .map_err(|e| e.message())?;

    let mut programs = Vec::new();
    for package in packages {
        if package.IsFramework().unwrap_or(true) || package.IsResourcePackage().unwrap_or(true) {
            continue;
        }
        // Sans entrée dans la liste des applications, ce n'est pas une app
        // visible (composants, dépendances) — Réglages ne les montre pas.
        let has_app = package
            .GetAppListEntries()
            .map(|entries| entries.Size().unwrap_or(0) > 0)
            .unwrap_or(false);
        if !has_app {
            continue;
        }
        let Ok(id) = package.Id() else {
            continue;
        };
        let full_name = id.FullName().map(|h| h.to_string()).unwrap_or_default();
        if full_name.is_empty() {
            continue;
        }

        let mut name = package.DisplayName().map(|h| h.to_string()).unwrap_or_default();
        if name.is_empty() || name.starts_with("ms-resource:") {
            name = id.Name().map(|h| h.to_string()).unwrap_or_default();
        }
        if name.is_empty() {
            continue;
        }

        let publisher = package
            .PublisherDisplayName()
            .ok()
            .map(|h| h.to_string())
            .filter(|s| !s.is_empty() && !s.starts_with("ms-resource:"));
        let version = id
            .Version()
            .ok()
            .map(|v| format!("{}.{}.{}.{}", v.Major, v.Minor, v.Build, v.Revision));
        let install_dir = package
            .InstalledPath()
            .ok()
            .map(|h| h.to_string())
            .filter(|s| !s.is_empty());
        let install_dir_source = install_dir.is_some().then_some(LocationSource::InstallLocation);

        programs.push(Program {
            id: format!("store:{full_name}"),
            name,
            version,
            publisher,
            installed_on: package.InstalledDate().ok().and_then(to_iso_date),
            size_bytes: None,
            origin: Origin::Store,
            scope: Scope::User,
            install_dir,
            install_dir_source,
            uninstall_string: None,
            quiet_uninstall_string: None,
            registry_key: None,
            package_full_name: Some(full_name.clone()),
            orphan: false,
            icon: Some(IconSource::Package { full_name }),
        });
    }
    Ok(programs)
}

fn to_iso_date(datetime: DateTime) -> Option<String> {
    let raw = datetime.UniversalTime;
    if raw <= 0 {
        return None;
    }
    let filetime = FILETIME {
        dwLowDateTime: (raw as u64 & 0xFFFF_FFFF) as u32,
        dwHighDateTime: ((raw as u64) >> 32) as u32,
    };
    let mut st = SYSTEMTIME::default();
    unsafe { FileTimeToSystemTime(&filetime, &mut st).ok()? };
    (1990..2200).contains(&st.wYear).then(|| {
        format!("{:04}-{:02}-{:02}", st.wYear, st.wMonth, st.wDay)
    })
}
