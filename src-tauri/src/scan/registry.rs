//! Le finder de registre. Les clés vraiment révélatrices sont peu nombreuses,
//! on les vise nommément (piège 4 : les deux vues WOW64 sont explicites, jamais
//! une moitié du monde). Les traces d'exécution (MuiCache, UserAssist en ROT13,
//! AppCompatFlags) sont réelles mais cosmétiques : catégorie à part, toujours
//! Douteux.
//!
//! Toute lecture passe par le joint d'environnement (`super::env::Registry`) :
//! `LiveRegistry` en production, un fixture en test. Le finder ne connaît plus
//! Win32, seulement des ruches (`Hive`) et des clés ouvertes (`RegKey`).

use super::env::{RegKey, Registry};
use super::name;
use super::score::{canon, Candidate, Context, Signal};
use super::{Category, ResidueKind};
use crate::inventory::parse_command_exe;
use crate::registry::{Hive, View};

const APP_PATHS: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths";
const CURRENT_VERSION: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion";

pub fn find(reg: &dyn Registry, ctx: &Context, out: &mut Vec<Candidate>) {
    orphan_uninstall_key(reg, ctx, out);
    software_keys(reg, ctx, out);
    app_paths(reg, ctx, out);
    let progids = associations(reg, ctx, out);
    open_with_progids(reg, &progids, out);
    startup(reg, ctx, out);
}

/// L'entrée Uninstall qui aurait dû mourir avec le désinstalleur et traîne
/// encore : le point de départ du nettoyage.
fn orphan_uninstall_key(reg: &dyn Registry, ctx: &Context, out: &mut Vec<Candidate>) {
    let Some(display) = &ctx.registry_key else {
        return;
    };
    if exists(reg, display) {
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
fn software_keys(reg: &dyn Registry, ctx: &Context, out: &mut Vec<Candidate>) {
    for (hive, view, display) in software_hives() {
        let Some(soft) = reg.open(hive, "SOFTWARE", view) else {
            continue;
        };
        for sub in soft.subkey_names() {
            if let Some(m) = name::match_name(&ctx.app, &sub) {
                let path = format!(r"{display}\{sub}");
                let mut c = Candidate::new(ResidueKind::RegistryKey, Category::Registry, path, sub.clone())
                    .signal(Signal::Name(m))
                    .compared(sub.clone());
                if soft.open_sub(&sub).is_some_and(|k| points_into_dir(&*k, ctx)) {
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
                            if publisher.open_sub(&app_sub).is_some_and(|k| points_into_dir(&*k, ctx)) {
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
fn app_paths(reg: &dyn Registry, ctx: &Context, out: &mut Vec<Candidate>) {
    if ctx.exe_names.is_empty() {
        return;
    }
    for (hive, view, display) in app_paths_hives() {
        let Some(base) = reg.open(hive, APP_PATHS, view) else {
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
fn startup(reg: &dyn Registry, ctx: &Context, out: &mut Vec<Candidate>) {
    for (hive, view, display) in run_hives() {
        for leaf in ["Run", "RunOnce"] {
            let Some(key) = reg.open(hive, &format!(r"{CURRENT_VERSION}\{leaf}"), view) else {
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

/// Associations enregistrées sous `SOFTWARE\Classes` : ProgID (types de
/// fichiers), protocoles URL (`hitools-delivery://`), fiches `Applications\<exe>`.
/// C'est la zone la plus dense et la plus partagée du registre — la barre de
/// sûreté y est donc haute. On ignore toute extension `.mp4` (partagée : jamais
/// la clé elle-même) et tout conteneur système ou COM (hors périmètre v1), et on
/// ne retient qu'une clé **nommée d'après le programme ou son éditeur** (exact ou
/// sous-chaîne, jamais du flou ici), ou **dont la commande d'ouverture renvoie
/// dans le dossier d'installation** — ce dernier lien étant le seul assez fort
/// pour présélectionner (Très sûr) ; un simple nom reste à revoir.
fn associations(reg: &dyn Registry, ctx: &Context, out: &mut Vec<Candidate>) -> Vec<String> {
    let mut progids = Vec::new();
    for (hive, view, sub, display) in association_hives() {
        let Some(classes) = reg.open(hive, sub, view) else {
            continue;
        };
        for entry in classes.subkey_names() {
            if is_shared_or_system(&entry) {
                continue;
            }
            let Some(key) = classes.open_sub(&entry) else {
                continue;
            };
            if let Some(c) = class_candidate(ctx, &*key, &entry, &format!(r"{display}\{entry}")) {
                out.push(c);
                progids.push(entry);
            }
        }
        registered_applications(ctx, &*classes, display, out);
    }
    progids
}

/// Sous chaque extension `.ext`, la clé `OpenWithProgids` liste — comme
/// **valeurs** nommées d'après des ProgID — les programmes déclarés capables de
/// l'ouvrir. La clé `.ext` est partagée entre applications : jamais retirée. On ne
/// retire que la **valeur** dont le nom est exactement un ProgID retenu pour le
/// programme (`progids`) — un pointeur « Ouvrir avec » qui survivrait à la classe
/// qu'on supprime. Aucun flou ici : correspondance de nom de ProgID exacte.
fn open_with_progids(reg: &dyn Registry, progids: &[String], out: &mut Vec<Candidate>) {
    if progids.is_empty() {
        return;
    }
    for (hive, view, sub, display) in association_hives() {
        let Some(classes) = reg.open(hive, sub, view) else {
            continue;
        };
        for ext in classes.subkey_names() {
            if !ext.starts_with('.') {
                continue;
            }
            let Some(openers) = classes.open_sub(&format!(r"{ext}\OpenWithProgids")) else {
                continue;
            };
            for value in openers.value_names() {
                if value.is_empty() || !progids.iter().any(|p| p.eq_ignore_ascii_case(&value)) {
                    continue;
                }
                out.push(
                    Candidate::new(
                        ResidueKind::RegistryValue,
                        Category::Registry,
                        format!(r"{display}\{ext}\OpenWithProgids"),
                        value.clone(),
                    )
                    .value(value.clone())
                    .signal(Signal::OpenWithProgid(ext.clone())),
                );
            }
        }
    }
}

/// Un ProgID ou un protocole : retenu s'il matche le nom / l'éditeur, ou si sa
/// commande d'ouverture (ou son icône) renvoie dans le dossier d'installation.
fn class_candidate(ctx: &Context, key: &dyn RegKey, name_: &str, path: &str) -> Option<Candidate> {
    let name_match = class_match(ctx, name_);
    let into_dir = opens_into_dir(key, ctx);
    if name_match.is_none() && !into_dir {
        return None;
    }
    let desc = if key.has_value("URL Protocol") {
        format!("Protocole URL « {name_}:// » enregistré par le programme.")
    } else {
        "Type de fichier ou ProgID enregistré par le programme.".to_string()
    };
    let mut c = Candidate::new(ResidueKind::RegistryKey, Category::Registry, path.to_string(), name_.to_string())
        .signal(Signal::Association(desc))
        .compared(name_.to_string());
    if into_dir {
        c = c.signal(Signal::ValueIntoDir);
    }
    if let Some(sig) = name_match {
        c = c.signal(sig);
    }
    Some(c)
}

/// `Classes\Applications\<exe>` : la fiche par-exécutable (menu « Ouvrir avec »).
fn registered_applications(ctx: &Context, classes: &dyn RegKey, display: &str, out: &mut Vec<Candidate>) {
    if ctx.exe_names.is_empty() {
        return;
    }
    let Some(apps) = classes.open_sub("Applications") else {
        return;
    };
    let present = apps.subkey_names();
    for exe in &ctx.exe_names {
        let Some(actual) = present.iter().find(|n| n.eq_ignore_ascii_case(exe)) else {
            continue;
        };
        let mut c = Candidate::new(
            ResidueKind::RegistryKey,
            Category::Registry,
            format!(r"{display}\Applications\{actual}"),
            actual.clone(),
        )
        .signal(Signal::Association("Fiche « Ouvrir avec » de l'exécutable du programme.".into()))
        .signal(Signal::ExeName);
        if apps.open_sub(actual).is_some_and(|k| opens_into_dir(&*k, ctx)) {
            c = c.signal(Signal::ValueIntoDir);
        }
        out.push(c);
    }
}

/// Le nom d'une clé de `Classes` matche le programme (signal `Name`) ou, à
/// défaut, son éditeur (`PublisherName`, pour créditer la bonne source dans la
/// preuve). Dans cette zone surchargée le flou (Close) est refusé : seuls
/// l'exact et la sous-chaîne comptent.
fn class_match(ctx: &Context, candidate: &str) -> Option<Signal> {
    if let Some(m) = strong(name::match_name(&ctx.app, candidate)) {
        return Some(Signal::Name(m));
    }
    ctx.distinctive_publisher()
        .and_then(|p| strong(name::match_name(p, candidate)))
        .map(Signal::PublisherName)
}

fn strong(m: Option<name::NameMatch>) -> Option<name::NameMatch> {
    m.filter(|m| matches!(m, name::NameMatch::Exact | name::NameMatch::Contains))
}

/// La commande `shell\open\command` ou l'icône `DefaultIcon` d'une classe
/// renvoie-t-elle un exécutable du dossier d'installation ? C'est le lien fort
/// qui rattache un ProgID / protocole au programme retiré.
fn opens_into_dir(key: &dyn RegKey, ctx: &Context) -> bool {
    if ctx.install_dir.is_none() {
        return false;
    }
    if let Some(cmd) = key.open_sub(r"shell\open\command").and_then(|k| k.string("")) {
        if parse_command_exe(&cmd).is_some_and(|exe| ctx.inside_install_dir(&canon(&exe))) {
            return true;
        }
    }
    if let Some(icon) = key.open_sub("DefaultIcon").and_then(|k| k.string("")) {
        let file = icon.rsplit_once(',').map_or(icon.as_str(), |(p, _)| p);
        if ctx.inside_install_dir(&canon(file.trim().trim_matches('"'))) {
            return true;
        }
    }
    false
}

/// Extensions de fichiers (partagées — jamais la clé elle-même), conteneurs
/// système et enregistrements COM (hors périmètre v1) : on ne les propose pas.
fn is_shared_or_system(name: &str) -> bool {
    if name.starts_with('.') || name.starts_with('*') {
        return true;
    }
    const SKIP: &[&str] = &[
        "clsid", "interface", "typelib", "appid", "record", "wow6432node",
        "applications", "local settings", "installer", "mime", "mediafoundation",
        "systemfileassociations", "unknown", "folder", "directory", "drive",
        "allfilesystemobjects", "desktopbackground", "libraryfolder",
        "networkexplorerfolder",
    ];
    let low = name.to_lowercase();
    SKIP.contains(&low.as_str())
}

pub fn find_traces(reg: &dyn Registry, ctx: &Context, out: &mut Vec<Candidate>) {
    muicache(reg, ctx, out);
    app_compat(reg, ctx, out);
    user_assist(reg, ctx, out);
}

fn muicache(reg: &dyn Registry, ctx: &Context, out: &mut Vec<Candidate>) {
    const SUB: &str =
        r"SOFTWARE\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache";
    const DISPLAY: &str =
        r"HKEY_CURRENT_USER\SOFTWARE\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache";
    let Some(key) = reg.open(Hive::CurrentUser, SUB, View::Default) else {
        return;
    };
    for value in key.value_names() {
        if let Some(sig) = trace_signal(&exe_of(&value), ctx) {
            out.push(trace(DISPLAY, value, sig));
        }
    }
}

fn app_compat(reg: &dyn Registry, ctx: &Context, out: &mut Vec<Candidate>) {
    const SUB: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\AppCompatFlags\Layers";
    let hives = [
        (Hive::CurrentUser, View::Default, format!(r"HKEY_CURRENT_USER\{SUB}")),
        (Hive::LocalMachine, View::Force64, format!(r"HKEY_LOCAL_MACHINE\{SUB}")),
    ];
    for (hive, view, display) in hives {
        let Some(key) = reg.open(hive, SUB, view) else {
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
fn user_assist(reg: &dyn Registry, ctx: &Context, out: &mut Vec<Candidate>) {
    const BASE: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\UserAssist";
    const DISPLAY: &str =
        r"HKEY_CURRENT_USER\SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\UserAssist";
    let Some(base) = reg.open(Hive::CurrentUser, BASE, View::Default) else {
        return;
    };
    for guid in base.subkey_names() {
        let Some(count) = reg.open(Hive::CurrentUser, &format!(r"{BASE}\{guid}\Count"), View::Default)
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

fn points_into_dir(key: &dyn RegKey, ctx: &Context) -> bool {
    const HINTS: &[&str] = &[
        "InstallLocation", "InstallDir", "InstallPath", "Install_Dir", "Path", "Location",
        "AppPath", "InstallFolder", "Directory",
    ];
    HINTS.iter().filter_map(|h| key.string(h)).any(|v| ctx.inside_install_dir(&canon(&v)))
}

fn exists(reg: &dyn Registry, display: &str) -> bool {
    let Some((root, sub)) = display.split_once('\\') else {
        return false;
    };
    let hive = match root {
        "HKEY_LOCAL_MACHINE" => Hive::LocalMachine,
        "HKEY_CURRENT_USER" => Hive::CurrentUser,
        _ => return false,
    };
    reg.open(hive, sub, View::Force64).is_some()
}

fn software_hives() -> [(Hive, View, &'static str); 3] {
    [
        (Hive::LocalMachine, View::Force64, r"HKEY_LOCAL_MACHINE\SOFTWARE"),
        (Hive::LocalMachine, View::Force32, r"HKEY_LOCAL_MACHINE\SOFTWARE\WOW6432Node"),
        (Hive::CurrentUser, View::Default, r"HKEY_CURRENT_USER\SOFTWARE"),
    ]
}

fn app_paths_hives() -> [(Hive, View, &'static str); 3] {
    [
        (Hive::LocalMachine, View::Force64, r"HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths"),
        (Hive::LocalMachine, View::Force32, r"HKEY_LOCAL_MACHINE\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\App Paths"),
        (Hive::CurrentUser, View::Default, r"HKEY_CURRENT_USER\SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths"),
    ]
}

fn run_hives() -> [(Hive, View, &'static str); 3] {
    [
        (Hive::LocalMachine, View::Force64, r"HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Windows\CurrentVersion"),
        (Hive::LocalMachine, View::Force32, r"HKEY_LOCAL_MACHINE\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion"),
        (Hive::CurrentUser, View::Default, r"HKEY_CURRENT_USER\SOFTWARE\Microsoft\Windows\CurrentVersion"),
    ]
}

/// Les vues de `…\Classes`. Le sous-chemin ouvert et le chemin d'affichage sont
/// **identiques et littéraux** (`WOW6432Node\Classes` en toutes lettres, en vue
/// 64 bits) : les ProgID et protocoles ne sont pas redirigés par WOW64, donc lire
/// le chemin exact évite les pièges de reflet et vise la clé physique qu'on
/// retirera.
fn association_hives() -> [(Hive, View, &'static str, &'static str); 3] {
    [
        (Hive::LocalMachine, View::Force64, r"SOFTWARE\Classes", r"HKEY_LOCAL_MACHINE\SOFTWARE\Classes"),
        (Hive::LocalMachine, View::Force64, r"SOFTWARE\WOW6432Node\Classes", r"HKEY_LOCAL_MACHINE\SOFTWARE\WOW6432Node\Classes"),
        (Hive::CurrentUser, View::Default, r"Software\Classes", r"HKEY_CURRENT_USER\SOFTWARE\Classes"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{Confidence, Residue, ScanSeed};
    use std::iter::once;
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
        KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ,
    };

    #[test]
    fn is_shared_or_system_ecarte_extensions_conteneurs_et_com() {
        for shared in [".mp4", ".exe", "*", "CLSID", "clsid", "Interface", "Applications", "WOW6432Node"] {
            assert!(is_shared_or_system(shared), "{shared} devrait être écarté");
        }
        for owned in ["VideoLAN.VLCPlugin.2", "hitools-delivery", "7-Zip.zip", "OBSStudio.1"] {
            assert!(!is_shared_or_system(owned), "{owned} ne devrait pas être écarté");
        }
    }

    // ---- Palier hermétique : le finder rejoué sur un registre en mémoire. ----
    //
    // Aucune clé réelle, aucun mutex de sérialisation : ces tests figent le
    // comportement du finder de bout en bout (candidats → scoring → vetos) sur un
    // registre choisi, ce que la CI exécute. C'est le filet de régression du
    // chantier phase 5, dont le joint d'environnement (`super::env`) est le socle.

    use crate::scan::env::Fixture;
    use crate::scan::score::finalize;
    use crate::scan::Guard;

    fn residues(seed: &ScanSeed, reg: &dyn Registry) -> Vec<Residue> {
        let ctx = Context::new(seed);
        let inventory = crate::inventory::Inventory { programs: Vec::new(), warnings: Vec::new() };
        let guard = Guard::new(seed, &inventory);
        let mut candidates = Vec::new();
        find(reg, &ctx, &mut candidates);
        find_traces(reg, &ctx, &mut candidates);
        candidates.into_iter().filter_map(|c| finalize(c, &ctx, &guard)).collect()
    }

    fn seed() -> ScanSeed {
        ScanSeed {
            name: "ExereseGolden".into(),
            publisher: Some("ExereseSoft".into()),
            install_dir: Some(r"C:\Program Files\ExereseGolden".into()),
            registry_key: Some(
                r"HKEY_CURRENT_USER\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\ExereseGolden"
                    .into(),
            ),
            executables: vec![r"C:\Program Files\ExereseGolden\golden.exe".into()],
            captured_shortcuts: Vec::new(),
        }
    }

    /// Le registre réel d'une désinstallation qui a laissé ses traces, reconstitué
    /// en mémoire : entrée Uninstall orpheline, clé `Software\<App>` pointant vers
    /// le dossier, App Paths, valeur Run, protocole URL, et une trace MuiCache.
    fn golden_registry() -> Fixture {
        let cu = Hive::CurrentUser;
        let cmd = r#""C:\Program Files\ExereseGolden\golden.exe" "%1""#;
        Fixture::new()
            // L'entrée Uninstall que le désinstalleur aurait dû retirer.
            .key(cu, View::Default, r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\ExereseGolden")
            // Software\<App> avec une valeur qui renvoie au dossier d'installation.
            .value(cu, View::Default, r"SOFTWARE\ExereseGolden", "InstallLocation", r"C:\Program Files\ExereseGolden")
            // App Paths nommée d'après l'exécutable.
            .key(cu, View::Default, r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\golden.exe")
            // Une valeur Run dont la commande relance l'exe du dossier.
            .value(cu, View::Default, r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run", "ExereseGolden", cmd)
            // Un protocole URL dont l'ouverture renvoie au dossier.
            .value(cu, View::Default, r"Software\Classes\ExereseGolden.Protocol", "URL Protocol", "")
            .value(cu, View::Default, r"Software\Classes\ExereseGolden.Protocol\shell\open\command", "", cmd)
            // Une trace d'exécution cosmétique (nom de valeur = chemin de l'exe).
            .value(
                cu,
                View::Default,
                r"SOFTWARE\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache",
                r"C:\Program Files\ExereseGolden\golden.exe.FriendlyAppName",
                "ExereseGolden",
            )
    }

    fn find_path<'a>(residues: &'a [Residue], path: &str) -> Option<&'a Residue> {
        residues.iter().find(|r| r.path.eq_ignore_ascii_case(path))
    }

    #[test]
    fn rapport_deterministe_sur_un_registre_reconstitue() {
        let reg = golden_registry();
        let r = residues(&seed(), &reg);

        let uninstall = find_path(
            &r,
            r"HKEY_CURRENT_USER\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\ExereseGolden",
        )
        .expect("l'entrée Uninstall orpheline");
        assert_eq!(uninstall.confidence, Confidence::TresSur);
        assert_eq!(uninstall.score, 100);

        let software =
            find_path(&r, r"HKEY_CURRENT_USER\SOFTWARE\ExereseGolden").expect("la clé Software\\<App>");
        assert_eq!(software.confidence, Confidence::TresSur, "nom exact + renvoi au dossier");
        assert!(software.evidence.iter().any(|e| e.contains("Renvoie vers le dossier")));

        let app_path = find_path(
            &r,
            r"HKEY_CURRENT_USER\SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\golden.exe",
        )
        .expect("l'entrée App Paths");
        assert_eq!(app_path.confidence, Confidence::Sur);

        let run =
            find_path(&r, r"HKEY_CURRENT_USER\SOFTWARE\Microsoft\Windows\CurrentVersion\Run")
                .expect("la valeur Run");
        assert_eq!(run.category, Category::Startup);
        assert_eq!(run.value_name.as_deref(), Some("ExereseGolden"));
        assert_eq!(run.confidence, Confidence::TresSur);

        let proto = find_path(&r, r"HKEY_CURRENT_USER\SOFTWARE\Classes\ExereseGolden.Protocol")
            .expect("le protocole URL");
        assert_eq!(proto.confidence, Confidence::TresSur);
        assert!(proto.evidence.iter().any(|e| e.contains("Protocole URL")));

        let trace = r.iter().find(|r| r.category == Category::Traces).expect("la trace MuiCache");
        assert_eq!(trace.confidence, Confidence::Douteux, "une trace reste toujours cosmétique");

        assert!(r.iter().all(|r| r.protected.is_none()), "rien de vétôté sur ce registre");
    }

    /// La zone `Classes` est partagée : seule la classe rattachée au programme
    /// sort. Une extension, un conteneur COM et un ProgID étranger restent intacts.
    #[test]
    fn les_classes_partagees_et_etrangeres_ne_sortent_pas() {
        let cu = Hive::CurrentUser;
        let cmd = r#""C:\Program Files\ExereseGolden\golden.exe" "%1""#;
        let reg = Fixture::new()
            .value(cu, View::Default, r"Software\Classes\ExereseGolden.Protocol\shell\open\command", "", cmd)
            .key(cu, View::Default, r"Software\Classes\.exrxgold")
            .key(cu, View::Default, r"Software\Classes\CLSID\{00000000-0000-0000-0000-000000000000}")
            .key(cu, View::Default, r"Software\Classes\Foreign.Thing");

        let r = residues(&seed(), &reg);
        let classes: Vec<_> = r
            .iter()
            .filter(|r| r.path.to_lowercase().contains(r"\classes\"))
            .map(|r| r.path.as_str())
            .collect();
        assert_eq!(
            classes,
            [r"HKEY_CURRENT_USER\SOFTWARE\Classes\ExereseGolden.Protocol"],
            "seule la classe du programme est proposée"
        );
    }

    /// Une valeur `.ext\OpenWithProgids` nommée d'après un ProgID du programme est
    /// proposée (Sûr) ; un ProgID étranger listé sous la même extension ne l'est
    /// jamais, et la clé `.ext` partagée non plus — hermétique, sans registre réel.
    #[test]
    fn openwithprogids_du_programme_seul_sur_une_extension_partagee() {
        let cu = Hive::CurrentUser;
        let cmd = r#""C:\Program Files\ExereseGolden\golden.exe" "%1""#;
        let reg = Fixture::new()
            .value(cu, View::Default, r"Software\Classes\ExereseGolden.Doc\shell\open\command", "", cmd)
            .value(cu, View::Default, r"Software\Classes\.exrxgold\OpenWithProgids", "ExereseGolden.Doc", "")
            .value(cu, View::Default, r"Software\Classes\.exrxgold\OpenWithProgids", "Foreign.App.1", "");

        let r = residues(&seed(), &reg);
        let owp: Vec<_> = r
            .iter()
            .filter(|r| r.kind == ResidueKind::RegistryValue && r.path.to_lowercase().contains("openwithprogids"))
            .collect();
        assert_eq!(owp.len(), 1, "seule la valeur du programme sort");
        assert_eq!(owp[0].value_name.as_deref(), Some("ExereseGolden.Doc"));
        assert_eq!(owp[0].confidence, Confidence::Sur, "lien précis, sous la présélection");
        assert!(r.iter().all(|r| r.value_name.as_deref() != Some("Foreign.App.1")));
    }

    // ---- Palier machine : de vraies clés HKCU jetables, sérialisées. ----

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(once(0)).collect()
    }

    fn create(subkey: &str) -> HKEY {
        let w = wide(subkey);
        let mut handle = HKEY::default();
        let status = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(w.as_ptr()),
                None,
                None,
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                None,
                &mut handle,
                None,
            )
        };
        assert!(!status.is_err(), "création de la clé de test {subkey}");
        handle
    }

    fn set(key: HKEY, name: PCWSTR, value: &str) {
        let w = wide(value);
        let bytes = unsafe { std::slice::from_raw_parts(w.as_ptr() as *const u8, w.len() * 2) };
        let status = unsafe { RegSetValueExW(key, name, None, REG_SZ, Some(bytes)) };
        assert!(!status.is_err(), "écriture d'une valeur de test");
    }

    /// Un vrai protocole URL fabriqué sous HKCU, dont la commande d'ouverture
    /// lance l'exe du (faux) dossier d'installation : le scan doit le retrouver,
    /// Très sûr, avec la preuve nommant le protocole. Sans admin, entièrement
    /// nettoyé même en cas d'échec.
    #[test]
    fn trouve_un_protocole_dont_la_commande_renvoie_au_dossier() {
        let _serial = crate::testlock::serial();
        let raw = std::env::temp_dir().join(format!("exerese-assoc-{}", std::process::id()));
        std::fs::create_dir_all(&raw).unwrap();
        // Forme longue, comme le résolveur d'inventaire en production : un %TEMP%
        // rendu en 8.3 (utilisateur de plus de huit caractères — `RUNNER~1` en CI)
        // ne matcherait pas la commande, que le finder, lui, redéploie en long.
        let raw_str = raw.to_string_lossy().into_owned();
        let dir = std::path::PathBuf::from(crate::inventory::resolve::long_path(&raw_str).unwrap_or(raw_str));
        let exe = dir.join("proto-app.exe");
        std::fs::write(&exe, b"x").unwrap();

        const KEY: &str = r"Software\Classes\ExereseAssocProto";
        let base = create(KEY);
        set(base, PCWSTR(wide("URL Protocol").as_ptr()), "");
        unsafe {
            let _ = RegCloseKey(base);
        }
        let command = create(&format!(r"{KEY}\shell\open\command"));
        set(command, PCWSTR::null(), &format!("\"{}\" \"%1\"", exe.display()));
        unsafe {
            let _ = RegCloseKey(command);
        }

        let seed = ScanSeed {
            name: "ExereseAssocProto".into(),
            publisher: None,
            install_dir: Some(dir.to_string_lossy().into_owned()),
            registry_key: None,
            executables: vec![exe.to_string_lossy().into_owned()],
            captured_shortcuts: Vec::new(),
        };
        let inventory = crate::inventory::collect().expect("inventaire");
        let report = crate::scan::run(&seed, &inventory);
        // Residue n'est pas Clone : on extrait ce qu'on vérifie avant le nettoyage.
        let outcome = report
            .residues
            .iter()
            .find(|r| r.path.eq_ignore_ascii_case(r"HKEY_CURRENT_USER\SOFTWARE\Classes\ExereseAssocProto"))
            .map(|r| (r.confidence, r.protected.is_none(), r.evidence.clone()));

        // Nettoyage avant les assertions : rien ne doit rester, même si elles échouent.
        unsafe {
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(wide(KEY).as_ptr()));
        }
        std::fs::remove_dir_all(&dir).ok();

        let (confidence, unprotected, evidence) = outcome.expect("le protocole doit être trouvé");
        assert_eq!(confidence, Confidence::TresSur, "nom exact + renvoi au dossier");
        assert!(unprotected, "rien ne doit le protéger");
        assert!(
            evidence.iter().any(|e| e.contains("Protocole URL")),
            "la preuve doit nommer le protocole : {evidence:?}"
        );
    }

    /// Une valeur `.ext\OpenWithProgids` nommée d'après un ProgID du programme est
    /// l'association « Ouvrir avec » résiduelle : proposée (Sûr — la valeur seule,
    /// jamais la clé `.ext` partagée), tandis qu'un ProgID étranger listé sous la
    /// même extension reste intact.
    #[test]
    fn valeur_openwithprogids_du_programme_proposee_etranger_ignore() {
        let _serial = crate::testlock::serial();
        let dir = std::env::temp_dir().join(format!("exerese-owp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("owp-app.exe");
        std::fs::write(&exe, b"x").unwrap();

        const PROGID: &str = "ExereseOwp.Document";
        const EXT: &str = ".exrxowp";
        // Le ProgID est rattaché au programme par sa commande d'ouverture → retenu.
        let command = create(&format!(r"Software\Classes\{PROGID}\shell\open\command"));
        set(command, PCWSTR::null(), &format!("\"{}\" \"%1\"", exe.display()));
        unsafe {
            let _ = RegCloseKey(command);
        }
        // Il figure comme opener de l'extension, à côté d'un ProgID étranger.
        let openers = create(&format!(r"Software\Classes\{EXT}\OpenWithProgids"));
        set(openers, PCWSTR(wide(PROGID).as_ptr()), "");
        set(openers, PCWSTR(wide("Foreign.App.1").as_ptr()), "");
        unsafe {
            let _ = RegCloseKey(openers);
        }

        let seed = ScanSeed {
            name: "ExereseOwp".into(),
            publisher: None,
            install_dir: Some(dir.to_string_lossy().into_owned()),
            registry_key: None,
            executables: vec![exe.to_string_lossy().into_owned()],
            captured_shortcuts: Vec::new(),
        };
        let inventory = crate::inventory::collect().expect("inventaire");
        let report = crate::scan::run(&seed, &inventory);

        let owp_path = format!(r"HKEY_CURRENT_USER\SOFTWARE\Classes\{EXT}\OpenWithProgids");
        let ours = report
            .residues
            .iter()
            .find(|r| {
                r.kind == ResidueKind::RegistryValue
                    && r.path.eq_ignore_ascii_case(&owp_path)
                    && r.value_name.as_deref() == Some(PROGID)
            })
            .map(|r| (r.confidence, r.protected.is_none()));
        let foreign_proposed =
            report.residues.iter().any(|r| r.value_name.as_deref() == Some("Foreign.App.1"));

        // Nettoyage avant les assertions : rien ne doit rester, même si elles échouent.
        unsafe {
            let _ = RegDeleteTreeW(
                HKEY_CURRENT_USER,
                PCWSTR(wide(&format!(r"Software\Classes\{PROGID}")).as_ptr()),
            );
            let _ = RegDeleteTreeW(
                HKEY_CURRENT_USER,
                PCWSTR(wide(&format!(r"Software\Classes\{EXT}")).as_ptr()),
            );
        }
        std::fs::remove_dir_all(&dir).ok();

        let (confidence, unprotected) =
            ours.expect("la valeur OpenWithProgids du programme doit être trouvée");
        assert_eq!(confidence, Confidence::Sur, "lien précis, mais volontairement sous la présélection");
        assert!(unprotected, "une valeur isolée sous Classes ne déclenche aucun veto");
        assert!(!foreign_proposed, "un ProgID étranger au programme ne doit jamais être proposé");
    }
}
