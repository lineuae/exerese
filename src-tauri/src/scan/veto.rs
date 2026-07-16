//! Les vetos : le filet qui prime sur tout score. Un item vétoté n'est jamais
//! retirable, quelle que soit sa confiance (PROJECT.md § Modèle de sécurité).
//! Du moins cher au plus cher : cross-référence (logique), runtime (nom), puis
//! propriété système (Win32), réservée aux zones machine et n'entrant en jeu
//! que sur un candidat déjà au-dessus du plancher.
//!
//! Le veto « signé Microsoft » de la spec reposait sur WinVerifyTrust +
//! WTHelperGetProvSignerFromChain pour lire le signataire ; ces helpers ne sont
//! pas exposés par windows 0.61, et une signature *valide* seule ne peut pas
//! vétôter (elle protégerait les résidus de toute app tierce signée). Il est
//! donc reporté (voir TODO.md). Les composants système restent couverts par la
//! propriété TrustedInstaller, la liste des runtimes et la cross-référence.

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{LocalFree, ERROR_SUCCESS, HLOCAL};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, GetNamedSecurityInfoW, SE_FILE_OBJECT,
};
use windows::Win32::Security::{OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID};

use super::score::canon;
use super::{name, signature, ResidueKind, ScanSeed};
use crate::inventory::Inventory;

const TRUSTED_INSTALLER_SID: &str =
    "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";

/// Composants partagés que rien ne doit retirer au nom d'une autre app : les
/// désinstaller casse le reste de la machine. Reconnus au nom.
const RUNTIME_MARKERS: &[&str] = &[
    "visual c++", "vc++ redist", "vcredist", "vc_redist", "vcruntime", "webview2",
    "directx", ".net framework", ".net runtime", ".net core", "dotnet",
    "microsoft edge webview", "windows sdk", "java(tm)", "java runtime", "jre",
    "openjdk", "redistributable", "microsoft edge update",
];

pub struct Guard {
    /// (dossier canonique, nom) des AUTRES programmes installés : un chemin qui
    /// y tombe leur appartient.
    other_dirs: Vec<(String, String)>,
    other_names: Vec<(String, String)>,
    seed_is_runtime: bool,
    /// Les jetons distinctifs de l'éditeur visé (son certificat de signature) :
    /// un fichier signé par lui est son propre résidu (à retirer) ; signé par un
    /// autre, il est protégé. Vide si l'éditeur est inconnu.
    target_brands: Vec<String>,
    machine_zones: Vec<String>,
    /// Racines qu'on ne propose jamais entières : C:\Windows, une racine de
    /// lecteur nue, la racine nue d'une zone (Program Files sans app). Défense
    /// en profondeur si un seed malformé arrivait avec un tel dossier.
    windir: String,
    zone_roots: Vec<String>,
}

impl Guard {
    pub fn new(seed: &ScanSeed, inventory: &Inventory) -> Guard {
        let seed_dir = seed.install_dir.as_deref().map(canon).filter(|d| !d.is_empty());
        let mut other_dirs = Vec::new();
        let mut other_names = Vec::new();
        for p in &inventory.programs {
            let same_key = p.registry_key.is_some() && p.registry_key == seed.registry_key;
            let same_dir = seed_dir.is_some() && p.install_dir.as_deref().map(canon) == seed_dir;
            let same_id = p.name == seed.name && p.publisher == seed.publisher;
            if same_key || same_dir || same_id {
                continue;
            }
            if let Some(dir) = &p.install_dir {
                let dir = canon(dir);
                if !dir.is_empty() {
                    other_dirs.push((dir, p.name.clone()));
                }
            }
            let flat = name::normalize(&p.name).flat;
            if !flat.is_empty() {
                other_names.push((flat, p.name.clone()));
            }
        }

        let env_canon = |v: &str| std::env::var(v).ok().map(|s| canon(&s)).filter(|s| !s.is_empty());
        let machine_zones: Vec<String> =
            ["ProgramFiles", "ProgramFiles(x86)", "ProgramData"].iter().filter_map(|v| env_canon(v)).collect();

        let mut zone_roots: Vec<String> = crate::shortcuts::user_zone_roots()
            .iter()
            .filter_map(|p| {
                let dir = canon(&p.to_string_lossy());
                (!dir.is_empty()).then_some(dir)
            })
            .collect();
        // %TEMP% : le résolveur l'écarte autrement (jamais un dossier d'install) ;
        // la garde, elle, refuse simplement qu'on le propose entier.
        if let Some(temp) = env_canon("TEMP") {
            zone_roots.push(temp);
        }
        // Les racines de raccourcis (menu Démarrer, Bureaux — dossier connu, donc
        // OneDrive compris —, SendTo) : jamais proposées entières, et la passe des
        // parents vides du retrait s'y arrête.
        for root in crate::shortcuts::shortcut_roots() {
            let dir = canon(&root.to_string_lossy());
            if !dir.is_empty() {
                zone_roots.push(dir);
            }
        }

        let target_brands = seed.publisher.as_deref().map(company_brands).unwrap_or_default();

        Guard {
            other_dirs,
            other_names,
            seed_is_runtime: is_runtime(&seed.name),
            target_brands,
            machine_zones,
            windir: env_canon("SystemRoot").unwrap_or_default(),
            zone_roots,
        }
    }

    /// Emplacement qu'on n'ajoute jamais, quel que soit le score. Fichiers : sous
    /// C:\Windows, une racine de lecteur nue, ou la racine nue d'une zone. Registre :
    /// une ruche, une clé trop haute ou un conteneur partagé (le retrait vise la clé
    /// d'un programme, jamais SOFTWARE ou Classes). Écarté en silence (jamais
    /// montré, pas même « protégé »).
    pub fn forbidden(&self, kind: ResidueKind, path: &str) -> bool {
        match kind {
            ResidueKind::Folder | ResidueKind::File | ResidueKind::Shortcut => {
                let low = canon(path);
                if low.len() <= 3 {
                    return true;
                }
                if !self.windir.is_empty() && under(&low, &self.windir) {
                    return true;
                }
                self.zone_roots.contains(&low)
            }
            ResidueKind::RegistryKey | ResidueKind::RegistryValue => {
                forbidden_registry(kind, path)
            }
            // Le « chemin » d'un objet système est un nom de service ou de tâche :
            // il ne se mesure à aucune zone.
            _ => false,
        }
    }

    /// Un autre programme installé porte exactement ce nom : le résidu pourrait
    /// être le sien. Pénalité, jamais veto — l'utilisateur tranche.
    pub fn rival(&self, match_text: &str) -> Option<String> {
        let flat = name::normalize(match_text).flat;
        if flat.chars().count() < 5 {
            return None;
        }
        self.other_names.iter().find(|(f, _)| *f == flat).map(|(_, raw)| raw.clone())
    }

    pub fn veto(&self, kind: ResidueKind, path: &str, label: &str) -> Option<String> {
        if !matches!(kind, ResidueKind::Folder | ResidueKind::File | ResidueKind::Shortcut) {
            return None;
        }
        let low = canon(path);

        if let Some((_, owner)) = self.other_dirs.iter().find(|(dir, _)| under(&low, dir)) {
            return Some(format!("Appartient à un autre programme installé, « {owner} »."));
        }

        if !self.seed_is_runtime && is_runtime(label) {
            return Some("Runtime partagé de Windows, laissé en place.".to_string());
        }

        if self.machine_zones.iter().any(|z| under(&low, z)) && is_trusted_installer(path) {
            return Some("Protégé par Windows (propriété TrustedInstaller).".to_string());
        }

        // Un fichier signé par un tiers — au premier chef Microsoft — n'est pas un
        // résidu du programme qu'on retire : on le protège. Signé par l'éditeur
        // visé lui-même, c'est bien son fichier, laissé retirable.
        if kind == ResidueKind::File {
            if let Some(subject) = signature::signer(path) {
                if !self.signer_is_target(&subject) {
                    return Some(if is_microsoft(&subject) {
                        format!("Signé par Microsoft (« {subject} ») — composant système laissé en place.")
                    } else {
                        format!("Signé par « {subject} », un éditeur distinct — laissé en place.")
                    });
                }
            }
        }
        None
    }

    /// Le sujet du certificat partage un jeton distinctif avec l'éditeur visé :
    /// c'est son propre fichier signé, donc retirable — jamais protégé de ce fait.
    fn signer_is_target(&self, subject: &str) -> bool {
        company_brands(subject).iter().any(|b| self.target_brands.contains(b))
    }
}

/// `low` est le chemin `base` lui-même ou situé dessous.
fn under(low: &str, base: &str) -> bool {
    low == base || low.starts_with(&format!("{base}\\"))
}

/// Une clé ne se supprime jamais trop haut : la ruche, `SOFTWARE` ou un conteneur
/// partagé (Classes, CurrentVersion, Run, Uninstall…) sont interdits en tant que
/// clés. Une valeur, elle, vit légitimement dans un conteneur partagé (Run,
/// OpenWithProgids) — seul son chemin doit être une clé lisible du périmètre.
fn forbidden_registry(kind: ResidueKind, display: &str) -> bool {
    let Some((_, sub)) = crate::registry::split_display(display) else {
        return true;
    };
    if kind == ResidueKind::RegistryValue {
        return false;
    }
    // `wow6432node` n'est qu'une couche de redirection : on la replie sur
    // `software\…` pour ne tenir la liste des conteneurs qu'une fois. Le `filter`
    // garde la frontière — `wow6432nodefoo` n'est pas replié —, et la racine nue
    // `software\wow6432node` retombe sur le garde-fou « moins de 2 segments ».
    let low = sub.to_lowercase();
    let folded = low
        .strip_prefix(r"software\wow6432node")
        .filter(|rest| rest.is_empty() || rest.starts_with('\\'))
        .map(|rest| format!("software{rest}"));
    let low = folded.unwrap_or(low);
    if low.split('\\').filter(|s| !s.is_empty()).count() < 2 {
        return true;
    }
    const CONTAINERS: &[&str] = &[
        r"software\classes",
        r"software\microsoft",
        r"software\microsoft\windows",
        r"software\microsoft\windows\currentversion",
        r"software\microsoft\windows\currentversion\uninstall",
        r"software\microsoft\windows\currentversion\app paths",
        r"software\microsoft\windows\currentversion\run",
        r"software\microsoft\windows\currentversion\runonce",
        r"software\microsoft\windows nt",
        r"software\microsoft\windows nt\currentversion",
    ];
    CONTAINERS.contains(&low.as_str())
}

fn is_runtime(name: &str) -> bool {
    let low = name.to_lowercase();
    RUNTIME_MARKERS.iter().any(|m| low.contains(m))
}

/// Les sujets Authenticode de Microsoft commencent tous par « Microsoft »
/// (« Microsoft Corporation », « Microsoft Windows »…).
fn is_microsoft(subject: &str) -> bool {
    subject.to_lowercase().starts_with("microsoft")
}

/// Formes juridiques sans valeur d'identité : « Foobar Inc » et « Foobar
/// Corporation » désignent le même éditeur. Retirées avant de comparer un sujet
/// de certificat à l'éditeur visé.
const CORP_SUFFIXES: &[&str] = &[
    "inc", "incorporated", "corp", "corporation", "co", "company", "llc", "llp",
    "ltd", "limited", "gmbh", "sa", "sas", "sarl", "ag", "ab", "spa", "srl", "plc", "pty", "the",
];

/// Les jetons distinctifs d'un nom d'éditeur : alphanumériques minuscules, hors
/// forme juridique, au moins quatre caractères. « Microsoft Corporation » →
/// `[microsoft]`. On garde les mots d'entreprise (Microsoft, Google) que la
/// normalisation des noms de programme, elle, écarte comme génériques.
fn company_brands(name: &str) -> Vec<String> {
    let mut out = Vec::new();
    for tok in name.to_lowercase().split(|c: char| !c.is_alphanumeric()) {
        if tok.len() >= 4 && !CORP_SUFFIXES.contains(&tok) && !out.iter().any(|o| o == tok) {
            out.push(tok.to_string());
        }
    }
    out
}

/// Propriétaire TrustedInstaller = fichier de composant Windows : intouchable,
/// même dans une zone blanche.
fn is_trusted_installer(path: &str) -> bool {
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    let mut sid = PSID::default();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    let status = unsafe {
        GetNamedSecurityInfoW(
            PCWSTR(wide.as_ptr()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&mut sid),
            None,
            None,
            None,
            &mut descriptor,
        )
    };
    if status != ERROR_SUCCESS {
        return false;
    }
    let matched = sid_string(sid).as_deref() == Some(TRUSTED_INSTALLER_SID);
    unsafe {
        let _ = LocalFree(Some(HLOCAL(descriptor.0)));
    }
    matched
}

fn sid_string(sid: PSID) -> Option<String> {
    let mut out = PWSTR::null();
    if unsafe { ConvertSidToStringSidW(sid, &mut out) }.is_err() || out.is_null() {
        return None;
    }
    let value = unsafe { out.to_string() }.ok();
    unsafe {
        let _ = LocalFree(Some(HLOCAL(out.0 as *mut _)));
    }
    value
}

#[cfg(test)]
mod tests {
    //! Le filet, figé sur des règles pures : `forbidden` (zones interdites),
    //! `rival` (homonymes) et `veto` (cross-référence, runtime) décident sans
    //! toucher la machine. Seule la propriété TrustedInstaller passe par Win32 —
    //! sur un chemin inexistant elle rend `false`, ce qui n'ouvre aucun veto.
    use super::*;
    use crate::inventory::{Origin, Program, Scope};

    fn seed(name: &str) -> ScanSeed {
        ScanSeed {
            name: name.into(),
            publisher: None,
            install_dir: None,
            registry_key: None,
            executables: Vec::new(),
            captured_shortcuts: Vec::new(),
        }
    }

    fn program(name: &str, install_dir: Option<&str>) -> Program {
        Program {
            id: format!("test::{name}"),
            name: name.into(),
            version: None,
            publisher: None,
            installed_on: None,
            size_bytes: None,
            origin: Origin::Exe,
            scope: Scope::Machine,
            install_dir: install_dir.map(str::to_string),
            install_dir_source: None,
            uninstall_string: None,
            quiet_uninstall_string: None,
            registry_key: Some(format!(r"HKEY_LOCAL_MACHINE\SOFTWARE\test-{name}")),
            package_full_name: None,
            orphan: false,
            icon: None,
        }
    }

    fn guard(seed_name: &str, programs: Vec<Program>) -> Guard {
        Guard::new(&seed(seed_name), &Inventory { programs, warnings: Vec::new() })
    }

    #[test]
    fn forbidden_registre_refuse_ruche_et_conteneurs() {
        let g = guard("Target", Vec::new());
        use ResidueKind::{RegistryKey, RegistryValue};
        // Trop haut : une ruche, `SOFTWARE` nu, une racine inconnue.
        assert!(g.forbidden(RegistryKey, r"HKEY_LOCAL_MACHINE\SOFTWARE"));
        assert!(g.forbidden(RegistryKey, r"HKEY_CLASSES_ROOT\.mp4"));
        // Conteneurs partagés — jamais retirés en tant que clé.
        assert!(g.forbidden(RegistryKey, r"HKEY_LOCAL_MACHINE\SOFTWARE\Classes"));
        assert!(g.forbidden(RegistryKey, r"HKEY_CURRENT_USER\SOFTWARE\Microsoft\Windows\CurrentVersion\Run"));
        // WOW6432Node n'est qu'une redirection : replié sur `software\classes`.
        assert!(g.forbidden(RegistryKey, r"HKEY_LOCAL_MACHINE\SOFTWARE\WOW6432Node\Classes"));
        // Une clé de programme ordinaire passe, y compris sous WOW6432Node.
        assert!(!g.forbidden(RegistryKey, r"HKEY_CURRENT_USER\SOFTWARE\7-Zip"));
        assert!(!g.forbidden(RegistryKey, r"HKEY_LOCAL_MACHINE\SOFTWARE\WOW6432Node\Foobar"));
        // Une valeur vit légitimement dans un conteneur partagé.
        assert!(!g.forbidden(RegistryValue, r"HKEY_CURRENT_USER\SOFTWARE\Microsoft\Windows\CurrentVersion\Run"));
    }

    #[test]
    fn forbidden_fichier_refuse_racine_et_windir() {
        let g = guard("Target", Vec::new());
        use ResidueKind::Folder;
        assert!(g.forbidden(Folder, r"C:\")); // racine de lecteur nue
        assert!(g.forbidden(Folder, "c:"));
        let windir = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        assert!(g.forbidden(Folder, &format!(r"{windir}\System32")));
        assert!(!g.forbidden(Folder, r"C:\Program Files\ZzzApp"));
    }

    #[test]
    fn rival_exige_cinq_caracteres_et_un_nom_present() {
        let g = guard("Target", vec![program("Foobar Suite", None), program("Ace", None)]);
        assert_eq!(g.rival("Foobar Suite").as_deref(), Some("Foobar Suite"));
        assert_eq!(g.rival("foobar   suite").as_deref(), Some("Foobar Suite")); // normalisé
        assert!(g.rival("Ace").is_none()); // 3 caractères : sous le plancher
        assert!(g.rival("Autre Chose").is_none());
    }

    #[test]
    fn veto_cross_reference_et_runtime() {
        let g = guard("Target App", vec![program("Other App", Some(r"C:\Program Files\OtherApp"))]);
        use ResidueKind::{Folder, RegistryKey};
        // Sous le dossier d'un AUTRE programme installé : intouchable.
        let owned = g.veto(Folder, r"C:\Program Files\OtherApp\bin", "bin");
        assert!(owned.as_deref().is_some_and(|m| m.contains("Other App")));
        // Un runtime partagé, reconnu au libellé, est protégé.
        let rt = g.veto(Folder, r"C:\Program Files\Shared\x", "Microsoft Visual C++ 2015 Redistributable");
        assert!(rt.as_deref().is_some_and(|m| m.contains("Runtime")));
        // Un objet non-fichier (clé) ne relève pas de ce veto.
        assert!(g.veto(RegistryKey, r"HKEY_CURRENT_USER\SOFTWARE\OtherApp", "x").is_none());
        // Un chemin d'app ordinaire, non runtime, hors des autres dossiers : rien.
        assert!(g.veto(Folder, r"C:\Program Files\Target\bin", "bin").is_none());
    }

    #[test]
    fn company_brands_ignore_les_formes_juridiques() {
        assert_eq!(company_brands("Microsoft Corporation"), vec!["microsoft"]);
        assert_eq!(company_brands("Foobar Inc."), vec!["foobar"]);
        assert_eq!(company_brands("Valve"), vec!["valve"]);
        assert!(company_brands("Ltd").is_empty()); // que du bruit juridique
    }

    /// Le veto « fichier signé » de bout en bout, sur un vrai binaire système à
    /// signature **embarquée**. Passe si la machine n'en expose aucun.
    #[test]
    fn veto_protege_un_fichier_signe_par_un_editeur_distinct() {
        let candidates = [
            r"C:\Windows\explorer.exe",
            r"C:\Windows\System32\cmd.exe",
            r"C:\Windows\System32\notepad.exe",
            r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
        ];
        let Some(signed) = candidates.into_iter().find(|p| signature::signer(p).is_some()) else {
            println!("aucun binaire à signature embarquée — test ignoré");
            return;
        };

        // Éditeur visé « Foobar » : le fichier signé Microsoft lui est étranger.
        let stranger = guard("Foobar", Vec::new());
        let reason = stranger.veto(ResidueKind::File, signed, "exe");
        assert!(
            reason.as_deref().is_some_and(|m| m.contains("Microsoft")),
            "un binaire signé Microsoft doit être protégé pour une autre cible : {reason:?}"
        );
        // Un dossier ne déclenche jamais la vérification de signature.
        assert!(stranger.veto(ResidueKind::Folder, signed, "exe").is_none());

        // Éditeur visé Microsoft : c'est son propre fichier → retirable.
        let mut ms = seed("Un composant");
        ms.publisher = Some("Microsoft Corporation".into());
        let owner = Guard::new(&ms, &Inventory { programs: Vec::new(), warnings: Vec::new() });
        assert!(
            owner.veto(ResidueKind::File, signed, "exe").is_none(),
            "l'éditeur signataire retire ses propres fichiers"
        );
    }
}
