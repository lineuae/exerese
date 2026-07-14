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
    let progids = associations(ctx, out);
    open_with_progids(&progids, out);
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

/// Associations enregistrées sous `SOFTWARE\Classes` : ProgID (types de
/// fichiers), protocoles URL (`hitools-delivery://`), fiches `Applications\<exe>`.
/// C'est la zone la plus dense et la plus partagée du registre — la barre de
/// sûreté y est donc haute. On ignore toute extension `.mp4` (partagée : jamais
/// la clé elle-même) et tout conteneur système ou COM (hors périmètre v1), et on
/// ne retient qu'une clé **nommée d'après le programme ou son éditeur** (exact ou
/// sous-chaîne, jamais du flou ici), ou **dont la commande d'ouverture renvoie
/// dans le dossier d'installation** — ce dernier lien étant le seul assez fort
/// pour présélectionner (Très sûr) ; un simple nom reste à revoir.
fn associations(ctx: &Context, out: &mut Vec<Candidate>) -> Vec<String> {
    let mut progids = Vec::new();
    for (root, view, sub, display) in association_hives() {
        let Some(classes) = Key::open(root, sub, view) else {
            continue;
        };
        for entry in classes.subkey_names() {
            if is_shared_or_system(&entry) {
                continue;
            }
            let Some(key) = classes.open_sub(&entry) else {
                continue;
            };
            if let Some(c) = class_candidate(ctx, &key, &entry, &format!(r"{display}\{entry}")) {
                out.push(c);
                progids.push(entry);
            }
        }
        registered_applications(ctx, &classes, display, out);
    }
    progids
}

/// Sous chaque extension `.ext`, la clé `OpenWithProgids` liste — comme
/// **valeurs** nommées d'après des ProgID — les programmes déclarés capables de
/// l'ouvrir. La clé `.ext` est partagée entre applications : jamais retirée. On ne
/// retire que la **valeur** dont le nom est exactement un ProgID retenu pour le
/// programme (`progids`) — un pointeur « Ouvrir avec » qui survivrait à la classe
/// qu'on supprime. Aucun flou ici : correspondance de nom de ProgID exacte.
fn open_with_progids(progids: &[String], out: &mut Vec<Candidate>) {
    if progids.is_empty() {
        return;
    }
    for (root, view, sub, display) in association_hives() {
        let Some(classes) = Key::open(root, sub, view) else {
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
fn class_candidate(ctx: &Context, key: &Key, name_: &str, path: &str) -> Option<Candidate> {
    let name_match = class_match(ctx, name_);
    let into_dir = opens_into_dir(key, ctx);
    if name_match.is_none() && !into_dir {
        return None;
    }
    let desc = if key.raw_value("URL Protocol").is_some() {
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
fn registered_applications(ctx: &Context, classes: &Key, display: &str, out: &mut Vec<Candidate>) {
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
        if apps.open_sub(actual).is_some_and(|k| opens_into_dir(&k, ctx)) {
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
fn opens_into_dir(key: &Key, ctx: &Context) -> bool {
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

/// Les vues de `…\Classes`. Le sous-chemin ouvert et le chemin d'affichage sont
/// **identiques et littéraux** (`WOW6432Node\Classes` en toutes lettres, en vue
/// 64 bits) : les ProgID et protocoles ne sont pas redirigés par WOW64, donc lire
/// le chemin exact évite les pièges de reflet et vise la clé physique qu'on
/// retirera.
fn association_hives() -> [(HKEY, View, &'static str, &'static str); 3] {
    [
        (HKEY_LOCAL_MACHINE, View::Force64, r"SOFTWARE\Classes", r"HKEY_LOCAL_MACHINE\SOFTWARE\Classes"),
        (HKEY_LOCAL_MACHINE, View::Force64, r"SOFTWARE\WOW6432Node\Classes", r"HKEY_LOCAL_MACHINE\SOFTWARE\WOW6432Node\Classes"),
        (HKEY_CURRENT_USER, View::Default, r"Software\Classes", r"HKEY_CURRENT_USER\SOFTWARE\Classes"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{Confidence, ScanSeed};
    use std::iter::once;
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegSetValueExW, KEY_WRITE,
        REG_OPTION_NON_VOLATILE, REG_SZ,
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
        let dir = std::env::temp_dir().join(format!("exerese-assoc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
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
