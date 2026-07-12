//! Le pré-vol, juste avant d'agir : le disque a pu bouger depuis le scan (une
//! app installée entre-temps, un fichier passé sous TrustedInstaller, un résidu
//! déjà disparu). Chaque item repasse donc existence + zones interdites + vetos
//! sur un inventaire frais, avec la même garde que le scan — le filet ne se
//! contourne jamais, pas même à l'instant du retrait.

use super::{files, RemovalItem};
use crate::registry::{split_display, Key, View};
use crate::scan::{Guard, ResidueKind};

/// Le sort d'un item au pré-vol. Seul `Clear` sera retiré ; `Skip` et `Refuse`
/// sont journalisés tels quels, preuves à l'appui.
pub enum Verdict {
    Clear,
    Skip(String),
    Refuse(String),
}

pub fn check(item: &RemovalItem, guard: &Guard) -> Verdict {
    if !still_present(item) {
        return Verdict::Skip("Déjà absent — plus rien à retirer.".into());
    }
    if guard.forbidden(item.kind, &item.path) {
        return Verdict::Refuse("Hors des zones autorisées.".into());
    }
    if let Some(reason) = guard.veto(item.kind, &item.path, &item.label) {
        return Verdict::Refuse(reason);
    }
    Verdict::Clear
}

fn still_present(item: &RemovalItem) -> bool {
    match item.kind {
        ResidueKind::Folder | ResidueKind::File | ResidueKind::Shortcut => files::exists(&item.path),
        ResidueKind::RegistryKey => key_open(&item.path).is_some(),
        ResidueKind::RegistryValue => match &item.value_name {
            Some(name) => key_open(&item.path).and_then(|k| k.raw_value(name)).is_some(),
            None => key_open(&item.path).is_some(),
        },
        ResidueKind::Service | ResidueKind::ScheduledTask | ResidueKind::FirewallRule => {
            super::system::still_present(item)
        }
    }
}

fn key_open(display: &str) -> Option<Key> {
    let (root, sub) = split_display(display)?;
    Key::open(root, sub, View::Force64)
}
