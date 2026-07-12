//! Le finder de registre. Les clés vraiment révélatrices sont peu nombreuses,
//! on les vise nommément (piège 4 : les deux vues WOW64 sont explicites, jamais
//! une moitié du monde). Les traces d'exécution (MuiCache, UserAssist en ROT13,
//! AppCompatFlags) sont réelles mais cosmétiques : catégorie à part, toujours
//! Douteux.

use windows::Win32::System::Registry::HKEY;

use super::name;
use super::score::{canon, Candidate, Context, Signal};
use super::{Category, ResidueKind};
use crate::inventory::parse_command_exe;
use crate::registry::{Key, View, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

const APP_PATHS: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths";
const CURRENT_VERSION: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion";

pub fn find(ctx: &Context, out: &mut Vec<Candidate>) {
    orphan_uninstall_key(ctx, out);
    software_keys(ctx, out);
    app_paths(ctx, out);
    startup(ctx, out);
}

/// L'entrée Uninstall qui aurait dû mourir avec le désinstalleur et traîne
/// encore : le point de départ du nettoyage.
fn orphan_uninstall_key(ctx: &Context, out: &mut Vec<Candidate>) {
    let Some(display) = &ctx.registry_key else {
        return;
    };
    if exists(display) {
        let label = display.rsplit('\\').next().unwrap_or(display).to_string();
        out.push(
            Candidate::new(ResidueKind::RegistryKey, Category::Registry, display.clone(), label)
                .signal(Signal::UninstallKey),
        );
    }
}

/// `Software\<App>` et `Software\<Éditeur>\<App>` dans les deux vues de HKLM et
/// sous HKCU. Le dossier d'éditeur n'est jamais proposé entier — seulement le
/// sous-dossier au nom du programme.
fn software_keys(ctx: &Context, out: &mut Vec<Candidate>) {
    for (root, view, display) in software_hives() {
        let Some(soft) = Key::open(root, "SOFTWARE", view) else {
            continue;
        };
        for sub in soft.subkey_names() {
            if let Some(m) = name::match_name(&ctx.app, &sub) {
                let path = format!(r"{display}\{sub}");
                let mut c = Candidate::new(ResidueKind::RegistryKey, Category::Registry, path, sub.clone())
                    .signal(Signal::Name(m))
                    .compared(sub.clone());
                if soft.open_sub(&sub).is_some_and(|k| points_into_dir(&k, ctx)) {
                    c = c.signal(Signal::ValueIntoDir);
                }
                out.push(c);
            } else if ctx.distinctive_publisher().is_some_and(|p| name::match_name(p, &sub).is_some()) {
                if let Some(publisher) = soft.open_sub(&sub) {
                    for app_sub in publisher.subkey_names() {
                        if let Some(m) = name::match_name(&ctx.app, &app_sub) {
                            let path = format!(r"{display}\{sub}\{app_sub}");
                            let mut c = Candidate::new(
                                ResidueKind::RegistryKey,
                                Category::Registry,
                                path,
                                app_sub.clone(),
                            )
                            .signal(Signal::Name(m))
                            .signal(Signal::PublisherFolder)
                            .compared(app_sub.clone());
                            if publisher.open_sub(&app_sub).is_some_and(|k| points_into_dir(&k, ctx)) {
                                c = c.signal(Signal::ValueIntoDir);
                            }
                            out.push(c);
                        }
                    }
                }
            }
        }
    }
}

/// Une entrée App Paths nommée d'après un exécutable du programme.
fn app_paths(ctx: &Context, out: &mut Vec<Candidate>) {
    if ctx.exe_names.is_empty() {
        return;
    }
    for (root, view, display) in app_paths_hives() {
        let Some(base) = Key::open(root, APP_PATHS, view) else {
            continue;
        };
        let present = base.subkey_names();
        for exe in &ctx.exe_names {
            if let Some(actual) = present.iter().find(|n| n.eq_ignore_ascii_case(exe)) {
                out.push(
                    Candidate::new(
                        ResidueKind::RegistryKey,
                        Category::Registry,
                        format!(r"{display}\{actual}"),
                        actual.clone(),
                    )
                    .signal(Signal::ExeName),
                );
            }
        }
    }
}

/// Démarrage automatique : une valeur Run/RunOnce dont la commande renvoie au
/// dossier, ou dont le nom est celui du programme.
fn startup(ctx: &Context, out: &mut Vec<Candidate>) {
    for (root, view, display) in run_hives() {
        for leaf in ["Run", "RunOnce"] {
            let Some(key) = Key::open(root, &format!(r"{CURRENT_VERSION}\{leaf}"), view) else {
                continue;
            };
            for value in key.value_names() {
                let into_dir = key
                    .string(&value)
                    .as_deref()
                    .and_then(parse_command_exe)
                    .is_some_and(|exe| ctx.inside_install_dir(&canon(&exe)));
                let name_match = name::match_name(&ctx.app, &value);
                if !into_dir && name_match.is_none() {
                    continue;
                }
                let mut c = Candidate::new(
                    ResidueKind::RegistryValue,
                    Category::Startup,
                    format!(r"{display}\{leaf}"),
                    value.clone(),
                )
                .value(value.clone());
                if into_dir {
                    c = c.signal(Signal::ValueIntoDir);
                }
                if let Some(m) = name_match {
                    c = c.signal(Signal::Name(m)).compared(value.clone());
                }
                out.push(c);
            }
        }
    }
}

pub fn find_traces(ctx: &Context, out: &mut Vec<Candidate>) {
    muicache(ctx, out);
    app_compat(ctx, out);
    user_assist(ctx, out);
}

fn muicache(ctx: &Context, out: &mut Vec<Candidate>) {
    const SUB: &str =
        r"SOFTWARE\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache";
    const DISPLAY: &str =
        r"HKEY_CURRENT_USER\SOFTWARE\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache";
    let Some(key) = Key::open(HKEY_CURRENT_USER, SUB, View::Default) else {
        return;
    };
    for value in key.value_names() {
        if let Some(sig) = trace_signal(&exe_of(&value), ctx) {
            out.push(trace(DISPLAY, value, sig));
        }
    }
}

fn app_compat(ctx: &Context, out: &mut Vec<Candidate>) {
    const SUB: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\AppCompatFlags\Layers";
    let hives = [
        (HKEY_CURRENT_USER, View::Default, format!(r"HKEY_CURRENT_USER\{SUB}")),
        (HKEY_LOCAL_MACHINE, View::Force64, format!(r"HKEY_LOCAL_MACHINE\{SUB}")),
    ];
    for (root, view, display) in hives {
        let Some(key) = Key::open(root, SUB, view) else {
            continue;
        };
        for value in key.value_names() {
            if let Some(sig) = trace_signal(&value, ctx) {
                out.push(trace(&display, value, sig));
            }
        }
    }
}

/// UserAssist : les noms de valeur sont des chemins encodés en ROT13 (piège 13).
fn user_assist(ctx: &Context, out: &mut Vec<Candidate>) {
    const BASE: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\UserAssist";
    const DISPLAY: &str =
        r"HKEY_CURRENT_USER\SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\UserAssist";
    let Some(base) = Key::open(HKEY_CURRENT_USER, BASE, View::Default) else {
        return;
    };
    for guid in base.subkey_names() {
        let Some(count) = Key::open(HKEY_CURRENT_USER, &format!(r"{BASE}\{guid}\Count"), View::Default)
        else {
            continue;
        };
        for value in count.value_names() {
            if let Some(sig) = trace_signal(&exe_of(&rot13(&value)), ctx) {
                out.push(trace(&format!(r"{DISPLAY}\{guid}\Count"), value, sig));
            }
        }
    }
}

/// Une trace correspond si son chemin est l'un des exécutables du programme ou
/// tombe dans son dossier — c'est le seul lien qu'on accepte, et il reste
/// cosmétique.
fn trace_signal(path: &str, ctx: &Context) -> Option<Signal> {
    let low = canon(path);
    if ctx.exe_paths.contains(&low) {
        Some(Signal::ExeName)
    } else if ctx.inside_install_dir(&low) {
        Some(Signal::InsideInstallDir)
    } else {
        None
    }
}

fn trace(display: &str, value: String, signal: Signal) -> Candidate {
    Candidate::new(ResidueKind::RegistryValue, Category::Traces, display.to_string(), value.clone())
        .value(value)
        .signal(signal)
        .at_most_doubtful()
}

/// Garde le chemin d'exécutable d'un nom de valeur, sans son suffixe éventuel
/// (`app.exe.FriendlyAppName`).
fn exe_of(value: &str) -> String {
    match value.to_lowercase().rfind(".exe") {
        Some(pos) => value[..pos + 4].to_string(),
        None => value.to_string(),
    }
}

fn rot13(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'a'..='z' => (b'a' + (c as u8 - b'a' + 13) % 26) as char,
            'A'..='Z' => (b'A' + (c as u8 - b'A' + 13) % 26) as char,
            _ => c,
        })
        .collect()
}

fn points_into_dir(key: &Key, ctx: &Context) -> bool {
    const HINTS: &[&str] = &[
        "InstallLocation", "InstallDir", "InstallPath", "Install_Dir", "Path", "Location",
        "AppPath", "InstallFolder", "Directory",
    ];
    HINTS.iter().filter_map(|h| key.string(h)).any(|v| ctx.inside_install_dir(&canon(&v)))
}

fn exists(display: &str) -> bool {
    let Some((root, sub)) = crate::registry::split_display(display) else {
        return false;
    };
    Key::open(root, sub, View::Force64).is_some()
}

fn software_hives() -> [(HKEY, View, &'static str); 3] {
    [
        (HKEY_LOCAL_MACHINE, View::Force64, r"HKEY_LOCAL_MACHINE\SOFTWARE"),
        (HKEY_LOCAL_MACHINE, View::Force32, r"HKEY_LOCAL_MACHINE\SOFTWARE\WOW6432Node"),
        (HKEY_CURRENT_USER, View::Default, r"HKEY_CURRENT_USER\SOFTWARE"),
    ]
}

fn app_paths_hives() -> [(HKEY, View, &'static str); 3] {
    [
        (HKEY_LOCAL_MACHINE, View::Force64, r"HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths"),
        (HKEY_LOCAL_MACHINE, View::Force32, r"HKEY_LOCAL_MACHINE\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\App Paths"),
        (HKEY_CURRENT_USER, View::Default, r"HKEY_CURRENT_USER\SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths"),
    ]
}

fn run_hives() -> [(HKEY, View, &'static str); 3] {
    [
        (HKEY_LOCAL_MACHINE, View::Force64, r"HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Windows\CurrentVersion"),
        (HKEY_LOCAL_MACHINE, View::Force32, r"HKEY_LOCAL_MACHINE\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion"),
        (HKEY_CURRENT_USER, View::Default, r"HKEY_CURRENT_USER\SOFTWARE\Microsoft\Windows\CurrentVersion"),
    ]
}
