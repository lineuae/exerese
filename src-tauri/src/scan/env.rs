//! Le joint d'environnement du moteur de scan (chantier phase 5). Un finder ne
//! lit plus le registre par un appel Win32 direct : il passe par ce trait.
//! `LiveRegistry` est la production (chaque appel retombe sur `registry::Key`) ;
//! un arbre en mémoire (`Fixture`, réservé aux tests) rejoue un registre choisi.
//! C'est ce qui rend un scan déterministe et hors-machine — donc figeable comme
//! filet de régression, et exécutable en CI.
//!
//! Le finder de registre est le premier converti (le plus dense en règles) ; les
//! finders fichiers et objets système suivront le même joint.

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

#[cfg(test)]
pub use fixture::Fixture;

#[cfg(test)]
mod fixture {
    //! Un registre en mémoire pour les tests. On y pose des clés et des valeurs
    //! (chaînes) par chemin absolu depuis une ruche, puis on l'interroge comme le
    //! vrai registre. La casse est ignorée à la recherche (le registre l'est) mais
    //! conservée dans ce que renvoie l'énumération — le finder s'en sert pour
    //! reconstruire un chemin d'affichage fidèle.

    use super::{RegKey, Registry};
    use crate::registry::{Hive, View};
    use std::collections::HashMap;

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
}
