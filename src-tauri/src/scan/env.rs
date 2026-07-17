//! Le joint d'environnement du moteur de scan (chantier phase 5). Un finder ne
//! lit plus le registre par un appel Win32 direct : il passe par ce trait.
//! `LiveRegistry` est la production (chaque appel retombe sur `registry::Key`) ;
//! un arbre en mémoire (`Fixture`, réservé aux tests) rejoue un registre choisi.
//! C'est ce qui rend un scan déterministe et hors-machine — donc figeable comme
//! filet de régression, et exécutable en CI.
//!
//! Les quatre finders y passent : registre (`Registry`/`RegKey`), fichiers
//! (`FileSystem`), objets système (`SystemObjects`) et raccourcis (`Shortcuts`).
//! Chacun a son provider `Live…` en production et son fixture en mémoire.

use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::registry::{Hive, Key, View};

/// L'accès au registre vu par un finder : ouvrir une clé par (ruche, chemin, vue
/// WOW64). La lecture fine se fait ensuite sur la clé ouverte.
pub trait Registry {
    fn open(&self, hive: Hive, path: &str, view: View) -> Option<Box<dyn RegKey + '_>>;
}

/// Une clé ouverte : énumérer ses sous-clés et ses valeurs, descendre à une
/// sous-clé, lire une valeur chaîne, ou tester la présence d'une valeur (le seul
/// besoin, par exemple, de `URL Protocol`, dont le contenu est vide).
pub trait RegKey {
    fn subkey_names(&self) -> Vec<String>;
    fn value_names(&self) -> Vec<String>;
    fn open_sub(&self, name: &str) -> Option<Box<dyn RegKey + '_>>;
    fn string(&self, name: &str) -> Option<String>;
    fn has_value(&self, name: &str) -> bool;
}

/// La production. Chaque appel est un appel Win32, via `registry::Key`.
pub struct LiveRegistry;

impl Registry for LiveRegistry {
    fn open(&self, hive: Hive, path: &str, view: View) -> Option<Box<dyn RegKey + '_>> {
        Key::open(hive.hkey(), path, view).map(live)
    }
}

struct LiveKey(Key);

fn live(k: Key) -> Box<dyn RegKey + 'static> {
    Box::new(LiveKey(k))
}

impl RegKey for LiveKey {
    fn subkey_names(&self) -> Vec<String> {
        self.0.subkey_names()
    }
    fn value_names(&self) -> Vec<String> {
        self.0.value_names()
    }
    fn open_sub(&self, name: &str) -> Option<Box<dyn RegKey + '_>> {
        self.0.open_sub(name).map(live)
    }
    fn string(&self, name: &str) -> Option<String> {
        self.0.string(name)
    }
    fn has_value(&self, name: &str) -> bool {
        self.0.raw_value(name).is_some()
    }
}

// --- Système de fichiers ----------------------------------------------------

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

/// L'accès disque vu par le finder de fichiers : les racines de zone (variables
/// d'environnement) et l'énumération **superficielle** d'un dossier (un niveau).
pub trait FileSystem {
    fn var(&self, name: &str) -> Option<PathBuf>;
    /// Les entrées directes d'un dossier, ou `None` s'il est illisible — la nuance
    /// compte : un dossier illisible n'est jamais « vide » (donc jamais proposé).
    fn read_dir(&self, path: &Path) -> Option<Vec<DirEntry>>;
    fn is_dir(&self, path: &Path) -> bool;
}

/// Une entrée de dossier réduite à ce que le finder regarde : chemin, nom, et les
/// deux booléens qui décident (dossier ? point de reparse, à ne jamais suivre ?).
pub struct DirEntry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub is_reparse: bool,
}

pub struct LiveFileSystem;

impl FileSystem for LiveFileSystem {
    fn var(&self, name: &str) -> Option<PathBuf> {
        std::env::var(name).ok().map(PathBuf::from)
    }
    fn read_dir(&self, path: &Path) -> Option<Vec<DirEntry>> {
        let entries = std::fs::read_dir(path).ok()?;
        Some(
            entries
                .flatten()
                .map(|e| DirEntry {
                    is_dir: e.file_type().is_ok_and(|t| t.is_dir()),
                    is_reparse: e
                        .metadata()
                        .is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0),
                    name: e.file_name().to_string_lossy().into_owned(),
                    path: e.path(),
                })
                .collect(),
        )
    }
    fn is_dir(&self, path: &Path) -> bool {
        path.is_dir()
    }
}

// --- Objets système ---------------------------------------------------------

/// Les objets système lus par leur API officielle : services (SCM) et tâches
/// planifiées (planificateur). Le finder ne garde qu'un objet dont l'exécutable
/// tombe dans le dossier d'installation ; l'énumération elle-même (Win32/COM
/// lourd) vit dans le provider `LiveSystemObjects`, avec le finder `system.rs`.
pub trait SystemObjects {
    fn services(&self) -> Vec<ServiceInfo>;
    fn tasks(&self) -> Vec<TaskInfo>;
}

#[derive(Clone)]
pub struct ServiceInfo {
    pub name: String,
    pub display: String,
    pub binary: String,
}

#[derive(Clone)]
pub struct TaskInfo {
    pub path: String,
    pub name: String,
    pub actions: Vec<String>,
}

// --- Raccourcis -------------------------------------------------------------

/// Les raccourcis (.lnk) résolus des zones couvertes (menu Démarrer, Bureau,
/// SendTo) et les dossiers directs de menu Démarrer, avec leur vacuité. La
/// résolution des cibles (COM/IShellLinkW) et le Bureau déplacé par OneDrive
/// (dossier connu) sont machine-touching : le provider `LiveShortcuts` (avec le
/// finder `links.rs`, trop lourd pour ce module) rend des cibles déjà résolues ;
/// le finder pur ne fait que le rapprochement avec le programme visé.
pub trait Shortcuts {
    fn resolved(&self) -> Vec<LinkInfo>;
    fn menu_folders(&self) -> Vec<MenuFolder>;
}

/// Un raccourci résolu : le chemin du .lnk et la cible vers laquelle il pointe.
#[derive(Clone)]
pub struct LinkInfo {
    pub lnk: PathBuf,
    pub target: String,
}

/// Un dossier direct d'une racine de menu Démarrer : le finder ne retient qu'un
/// dossier **vide** au nom du programme (coquille laissée par le désinstalleur).
#[derive(Clone)]
pub struct MenuFolder {
    pub path: PathBuf,
    pub name: String,
    pub is_empty: bool,
}

#[cfg(test)]
pub use fixture::{Fixture, FsFixture, ShortcutFixture, SystemFixture};

#[cfg(test)]
mod fixture {
    //! Un registre en mémoire pour les tests. On y pose des clés et des valeurs
    //! (chaînes) par chemin absolu depuis une ruche, puis on l'interroge comme le
    //! vrai registre. La casse est ignorée à la recherche (le registre l'est) mais
    //! conservée dans ce que renvoie l'énumération — le finder s'en sert pour
    //! reconstruire un chemin d'affichage fidèle.

    use super::{
        DirEntry, FileSystem, LinkInfo, MenuFolder, RegKey, Registry, ServiceInfo, Shortcuts,
        SystemObjects, TaskInfo,
    };
    use crate::registry::{Hive, View};
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};

    #[derive(Default)]
    pub struct Fixture {
        stores: HashMap<(Hive, View), Node>,
    }

    #[derive(Default)]
    struct Node {
        children: Vec<(String, Node)>,
        values: Vec<(String, String)>,
    }

    impl Fixture {
        pub fn new() -> Fixture {
            Fixture::default()
        }

        /// Crée la clé (et ses parents) au chemin donné, sans valeur.
        pub fn key(self, hive: Hive, view: View, path: &str) -> Fixture {
            self.at(hive, view, path, |_| {})
        }

        /// Pose une valeur chaîne sous la clé au chemin donné ; nom vide = valeur
        /// par défaut de la clé.
        pub fn value(self, hive: Hive, view: View, path: &str, name: &str, data: &str) -> Fixture {
            self.at(hive, view, path, |node| set_value(node, name, data))
        }

        fn at(mut self, hive: Hive, view: View, path: &str, f: impl FnOnce(&mut Node)) -> Fixture {
            let root = self.stores.entry(bucket(hive, view)).or_default();
            f(descend_mut(root, path));
            self
        }
    }

    impl Registry for Fixture {
        fn open(&self, hive: Hive, path: &str, view: View) -> Option<Box<dyn RegKey + '_>> {
            let root = self.stores.get(&bucket(hive, view))?;
            descend(root, path).map(|n| Box::new(Handle(n)) as Box<dyn RegKey + '_>)
        }
    }

    struct Handle<'a>(&'a Node);

    impl RegKey for Handle<'_> {
        fn subkey_names(&self) -> Vec<String> {
            self.0.children.iter().map(|(n, _)| n.clone()).collect()
        }
        fn value_names(&self) -> Vec<String> {
            self.0.values.iter().map(|(n, _)| n.clone()).collect()
        }
        fn open_sub(&self, name: &str) -> Option<Box<dyn RegKey + '_>> {
            descend(self.0, name).map(|n| Box::new(Handle(n)) as Box<dyn RegKey + '_>)
        }
        fn string(&self, name: &str) -> Option<String> {
            let v = self.0.values.iter().find(|(n, _)| n.eq_ignore_ascii_case(name))?.1.trim();
            (!v.is_empty()).then(|| v.to_string())
        }
        fn has_value(&self, name: &str) -> bool {
            self.0.values.iter().any(|(n, _)| n.eq_ignore_ascii_case(name))
        }
    }

    /// HKCU n'est pas redirigé par WOW64 : toutes ses vues visent le même magasin.
    /// Sous HKLM, `Force64`/`Force32` restent bien deux magasins distincts.
    fn bucket(hive: Hive, view: View) -> (Hive, View) {
        let view = if hive == Hive::CurrentUser { View::Default } else { view };
        (hive, view)
    }

    fn segments(path: &str) -> impl Iterator<Item = &str> {
        path.split('\\').filter(|s| !s.is_empty())
    }

    fn descend<'a>(mut node: &'a Node, path: &str) -> Option<&'a Node> {
        for seg in segments(path) {
            node = &node.children.iter().find(|(n, _)| n.eq_ignore_ascii_case(seg))?.1;
        }
        Some(node)
    }

    fn descend_mut<'a>(root: &'a mut Node, path: &str) -> &'a mut Node {
        let mut node = root;
        for seg in segments(path) {
            let idx = match node.children.iter().position(|(n, _)| n.eq_ignore_ascii_case(seg)) {
                Some(i) => i,
                None => {
                    node.children.push((seg.to_string(), Node::default()));
                    node.children.len() - 1
                }
            };
            node = &mut node.children[idx].1;
        }
        node
    }

    fn set_value(node: &mut Node, name: &str, data: &str) {
        match node.values.iter_mut().find(|(n, _)| n.eq_ignore_ascii_case(name)) {
            Some(v) => v.1 = data.to_string(),
            None => node.values.push((name.to_string(), data.to_string())),
        }
    }

    // --- Système de fichiers en mémoire -------------------------------------

    /// Un disque en mémoire : des racines de zone (variables) et un arbre de
    /// dossiers/fichiers posés par chemin absolu. Le finder l'énumère comme le
    /// vrai. Chemins insensibles à la casse, casse et ordre d'origine conservés.
    #[derive(Default)]
    pub struct FsFixture {
        vars: HashMap<String, PathBuf>,
        nodes: HashMap<String, FsNode>,
    }

    struct FsNode {
        path: PathBuf,
        name: String,
        is_dir: bool,
        is_reparse: bool,
        children: Vec<String>,
    }

    impl FsFixture {
        pub fn new() -> FsFixture {
            FsFixture::default()
        }

        pub fn var(mut self, name: &str, path: &str) -> FsFixture {
            self.vars.insert(name.to_string(), PathBuf::from(path));
            self
        }

        pub fn dir(self, path: &str) -> FsFixture {
            self.add(path, true, false)
        }

        pub fn file(self, path: &str) -> FsFixture {
            self.add(path, false, false)
        }

        /// Un point de reparse (jonction) — le finder ne doit jamais le suivre.
        pub fn junction(self, path: &str) -> FsFixture {
            self.add(path, true, true)
        }

        fn add(mut self, path: &str, is_dir: bool, is_reparse: bool) -> FsFixture {
            let pb = PathBuf::from(path);
            let name = leaf(&pb);
            let node = self.nodes.entry(norm(path)).or_insert_with(|| FsNode::dir(pb.clone()));
            node.name = name;
            node.is_dir = is_dir;
            node.is_reparse = is_reparse;

            // Relie chaque maillon à son parent, en créant les ancêtres (dossiers)
            // manquants : un chemin à plusieurs niveaux sous une racine de zone doit
            // rester atteignable par énumérations successives (racine → … → cible).
            let mut child = pb;
            while let Some(parent) = child.parent().map(Path::to_path_buf).filter(|p| !p.as_os_str().is_empty()) {
                let clow = norm(&child.to_string_lossy());
                let entry = self
                    .nodes
                    .entry(norm(&parent.to_string_lossy()))
                    .or_insert_with(|| FsNode::dir(parent.clone()));
                if !entry.children.contains(&clow) {
                    entry.children.push(clow);
                }
                child = parent;
            }
            self
        }
    }

    impl FsNode {
        fn dir(path: PathBuf) -> FsNode {
            let name = leaf(&path);
            FsNode { path, name, is_dir: true, is_reparse: false, children: Vec::new() }
        }
    }

    impl FileSystem for FsFixture {
        fn var(&self, name: &str) -> Option<PathBuf> {
            self.vars.get(name).cloned()
        }
        fn read_dir(&self, path: &Path) -> Option<Vec<DirEntry>> {
            let node = self.nodes.get(&norm(&path.to_string_lossy()))?;
            if !node.is_dir {
                return None;
            }
            Some(
                node.children
                    .iter()
                    .filter_map(|c| self.nodes.get(c))
                    .map(|n| DirEntry {
                        path: n.path.clone(),
                        name: n.name.clone(),
                        is_dir: n.is_dir,
                        is_reparse: n.is_reparse,
                    })
                    .collect(),
            )
        }
        fn is_dir(&self, path: &Path) -> bool {
            self.nodes.get(&norm(&path.to_string_lossy())).is_some_and(|n| n.is_dir)
        }
    }

    fn norm(path: &str) -> String {
        path.to_lowercase().replace('/', "\\").trim_end_matches('\\').to_string()
    }

    fn leaf(path: &Path) -> String {
        path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }

    // --- Objets système en mémoire ------------------------------------------

    /// Des services et tâches choisis, que le finder filtre par « exécutable dans
    /// le dossier d'installation » sans toucher au SCM ni au planificateur.
    #[derive(Default)]
    pub struct SystemFixture {
        services: Vec<ServiceInfo>,
        tasks: Vec<TaskInfo>,
    }

    impl SystemFixture {
        pub fn new() -> SystemFixture {
            SystemFixture::default()
        }

        pub fn service(mut self, name: &str, display: &str, binary: &str) -> SystemFixture {
            self.services.push(ServiceInfo {
                name: name.to_string(),
                display: display.to_string(),
                binary: binary.to_string(),
            });
            self
        }

        pub fn task(mut self, path: &str, name: &str, actions: &[&str]) -> SystemFixture {
            self.tasks.push(TaskInfo {
                path: path.to_string(),
                name: name.to_string(),
                actions: actions.iter().map(|a| a.to_string()).collect(),
            });
            self
        }
    }

    impl SystemObjects for SystemFixture {
        fn services(&self) -> Vec<ServiceInfo> {
            self.services.clone()
        }
        fn tasks(&self) -> Vec<TaskInfo> {
            self.tasks.clone()
        }
    }

    // --- Raccourcis en mémoire ----------------------------------------------

    /// Des raccourcis résolus et des dossiers de menu choisis, que le finder
    /// rapproche du programme sans toucher à COM ni au disque.
    #[derive(Default)]
    pub struct ShortcutFixture {
        links: Vec<LinkInfo>,
        folders: Vec<MenuFolder>,
    }

    impl ShortcutFixture {
        pub fn new() -> ShortcutFixture {
            ShortcutFixture::default()
        }

        pub fn link(mut self, lnk: &str, target: &str) -> ShortcutFixture {
            self.links.push(LinkInfo { lnk: PathBuf::from(lnk), target: target.to_string() });
            self
        }

        /// Un dossier de menu Démarrer, vide ou non ; son nom est le dernier segment.
        pub fn menu_folder(mut self, path: &str, is_empty: bool) -> ShortcutFixture {
            let pb = PathBuf::from(path);
            self.folders.push(MenuFolder { name: leaf(&pb), path: pb, is_empty });
            self
        }
    }

    impl Shortcuts for ShortcutFixture {
        fn resolved(&self) -> Vec<LinkInfo> {
            self.links.clone()
        }
        fn menu_folders(&self) -> Vec<MenuFolder> {
            self.folders.clone()
        }
    }
}
