use std::path::Path;

use windows::core::{w, HSTRING, HRESULT, PCWSTR};
use windows::Management::Deployment::PackageManager;
use windows::Win32::Foundation::ERROR_CANCELLED;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use super::UninstallRequest;
use crate::inventory::{is_msiexec, Origin};
use crate::registry::expand_env;

/// Le désinstalleur classique se lance et rend la main ; sa fin se détecte par
/// la disparition de la clé (Watch). La suppression d'un paquet Store est
/// synchrone et son résultat est connu tout de suite (Completed).
pub enum Launched {
    Watch { command: String },
    Completed { command: String },
}

pub fn run(req: &UninstallRequest, product_code: Option<&str>) -> Result<Launched, String> {
    match req.origin {
        Origin::Store => {
            let full = req
                .package_full_name
                .as_deref()
                .ok_or("Identifiant de paquet manquant.")?;
            remove_store(full)?;
            Ok(Launched::Completed { command: format!("Windows · suppression de {full}") })
        }
        Origin::Msi | Origin::Exe => {
            let (exe, args) = uninstall_command(req, product_code)?;
            shell_execute(&exe, &args)?;
            let command = if args.is_empty() { exe } else { format!("{exe} {args}") };
            Ok(Launched::Watch { command })
        }
    }
}

/// exérèse ne remplace jamais le désinstalleur : il relance sa propre commande.
/// Pour un MSI on préfère synthétiser `msiexec /X{code}` — plus sûr qu'une
/// UninstallString qui contient parfois `/I` (réinstalle au lieu de retirer).
fn uninstall_command(
    req: &UninstallRequest,
    product_code: Option<&str>,
) -> Result<(String, String), String> {
    if req.origin == Origin::Msi {
        if let Some(code) = product_code {
            return Ok(("msiexec.exe".to_string(), format!("/X{code}")));
        }
    }
    let raw = req
        .uninstall_string
        .as_deref()
        .or(req.quiet_uninstall_string.as_deref())
        .ok_or("Commande de désinstallation introuvable.")?;
    let (exe, mut args) = split_command(raw).ok_or("Commande de désinstallation illisible.")?;
    if is_msiexec(&exe) {
        args = to_uninstall_args(&args);
    }
    Ok((exe, args))
}

/// Sépare une ligne de commande en exécutable + arguments, en respectant les
/// guillemets et les chemins non cités qui contiennent des espaces.
fn split_command(raw: &str) -> Option<(String, String)> {
    let s = expand_env(raw.trim());
    if s.is_empty() {
        return None;
    }
    if let Some(rest) = s.strip_prefix('"') {
        let end = rest.find('"')?;
        let exe = rest[..end].trim().to_string();
        let args = rest[end + 1..].trim().to_string();
        return (!exe.is_empty()).then_some((exe, args));
    }
    if Path::new(&s).is_file() {
        return Some((s, String::new()));
    }
    // Chemin non cité avec espaces : le plus long préfixe existant l'emporte.
    let mut cut = None;
    for (i, _) in s.match_indices(' ') {
        if Path::new(&s[..i]).is_file() {
            cut = Some(i);
        }
    }
    if let Some(i) = cut {
        return Some((s[..i].to_string(), s[i..].trim().to_string()));
    }
    if let Some(i) = s.find(" /").or_else(|| s.find(" -")) {
        let exe = s[..i].trim().to_string();
        return (!exe.is_empty()).then_some((exe, s[i..].trim().to_string()));
    }
    let mut parts = s.splitn(2, ' ');
    let exe = parts.next()?.trim().to_string();
    let args = parts.next().unwrap_or("").trim().to_string();
    (!exe.is_empty()).then_some((exe, args))
}

/// `/I{GUID}` (installe) → `/X{GUID}` (retire) ; le reste des arguments passe.
fn to_uninstall_args(args: &str) -> String {
    args.split_whitespace()
        .map(|t| {
            if t.starts_with("/I{") || t.starts_with("/i{") {
                format!("/X{}", &t[2..])
            } else {
                t.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// « open », comme un double-clic depuis Réglages : le manifeste du
/// désinstalleur (ou le service MSI) déclenche l'UAC de lui-même. exérèse ne
/// s'élève pas — son besoin propre n'arrive qu'en phase 5.
fn shell_execute(exe: &str, args: &str) -> Result<(), String> {
    let file = wide(exe);
    let params = wide(args);
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let result = unsafe {
        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOASYNC,
            lpVerb: w!("open"),
            lpFile: PCWSTR(file.as_ptr()),
            lpParameters: if args.is_empty() { PCWSTR::null() } else { PCWSTR(params.as_ptr()) },
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        ShellExecuteExW(&mut info)
    };
    if com.is_ok() {
        unsafe { CoUninitialize() };
    }
    result.map_err(|e| {
        if e.code() == HRESULT::from_win32(ERROR_CANCELLED.0) {
            "Lancement annulé (élévation refusée ?).".to_string()
        } else {
            format!("Le désinstalleur n'a pas pu être lancé : {}", e.message())
        }
    })
}

fn remove_store(full_name: &str) -> Result<(), String> {
    let manager = PackageManager::new().map_err(|e| e.message())?;
    let operation = manager
        .RemovePackageAsync(&HSTRING::from(full_name))
        .map_err(|e| e.message())?;
    let result = operation.get().map_err(|e| e.message())?;
    if let Ok(code) = result.ExtendedErrorCode() {
        if code.is_err() {
            let text = result.ErrorText().map(|h| h.to_string()).unwrap_or_default();
            return Err(if text.trim().is_empty() {
                "La suppression du paquet a échoué.".to_string()
            } else {
                text
            });
        }
    }
    Ok(())
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_exe_cite_avec_arguments() {
        let (exe, args) = split_command(r#""C:\Program Files\App\uninstall.exe" /S /norestart"#).unwrap();
        assert_eq!(exe, r"C:\Program Files\App\uninstall.exe");
        assert_eq!(args, "/S /norestart");
    }

    #[test]
    fn split_exe_cite_sans_argument() {
        let (exe, args) = split_command(r#""C:\Apps\Tool\unins000.exe""#).unwrap();
        assert_eq!(exe, r"C:\Apps\Tool\unins000.exe");
        assert!(args.is_empty());
    }

    #[test]
    fn split_msiexec_non_cite() {
        let (exe, args) = split_command(r"MsiExec.exe /X{A1B2C3D4-1111-2222-3333-444455556666}").unwrap();
        assert_eq!(exe, "MsiExec.exe");
        assert_eq!(args, "/X{A1B2C3D4-1111-2222-3333-444455556666}");
    }

    #[test]
    fn normalise_install_en_desinstallation() {
        assert_eq!(
            to_uninstall_args("/I{A1B2C3D4-1111-2222-3333-444455556666} /qn"),
            "/X{A1B2C3D4-1111-2222-3333-444455556666} /qn"
        );
        // Un /X déjà présent ne bouge pas.
        assert_eq!(to_uninstall_args("/X{DEAD-BEEF}"), "/X{DEAD-BEEF}");
    }

    #[test]
    fn msi_synthetise_depuis_le_code_produit() {
        let req = UninstallRequest {
            name: "Truc".into(),
            publisher: None,
            version: None,
            origin: Origin::Msi,
            scope: crate::inventory::Scope::Machine,
            install_dir: None,
            size_bytes: None,
            installed_on: None,
            registry_key: None,
            uninstall_string: Some("MsiExec.exe /I{GUID}".into()),
            quiet_uninstall_string: None,
            package_full_name: None,
            orphan: false,
        };
        let code = "{A1B2C3D4-1111-2222-3333-444455556666}";
        let (exe, args) = uninstall_command(&req, Some(code)).unwrap();
        assert_eq!(exe, "msiexec.exe");
        assert_eq!(args, format!("/X{code}"));
    }
}
