//! Géométrie de la fenêtre conservée entre deux lancements, sous
//! `%APPDATA%\exerese\window.json`. Fait main, comme les réglages.
//!
//! Deux subtilités portent tout le module :
//!
//! - On mémorise les bornes **normales** (hors maximisation). Sinon, fermer
//!   maximisé sauvegarderait le plein écran comme taille de « dé-maximisation »,
//!   et la fenêtre ne retrouverait jamais son gabarit voulu. Les événements de la
//!   fenêtre tiennent ces bornes à jour ; la maximisation ne fait que lever un
//!   drapeau, sans écraser les bornes.
//! - Une position n'est restaurée que si elle retombe sur un écran présent. Un
//!   moniteur débranché entre deux sessions ne doit pas ouvrir la fenêtre dans le
//!   vide, hors de portée de la souris.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tauri::{PhysicalPosition, PhysicalSize, WebviewWindow};

#[derive(Serialize, Deserialize, Clone, Copy)]
struct Bounds {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    maximized: bool,
}

/// Les dernières bornes connues, tenues à jour à chaque déplacement /
/// redimensionnement et écrites une seule fois, à la fermeture. Partagées entre
/// le gestionnaire d'événements et la sortie — d'où l'`Arc<Mutex>`.
#[derive(Default, Clone)]
pub struct Tracker(Arc<Mutex<Option<Bounds>>>);

fn file() -> Option<PathBuf> {
    crate::appdata::base().ok().map(|d| d.join("window.json"))
}

fn read() -> Option<Bounds> {
    let raw = std::fs::read_to_string(file()?).ok()?;
    serde_json::from_str(&raw).ok()
}

/// Applique la géométrie sauvegardée à l'ouverture. La taille précède la
/// maximisation : elle fixe la taille de dé-maximisation.
pub fn restore(window: &WebviewWindow) {
    let Some(b) = read() else {
        return;
    };
    let _ = window.set_size(PhysicalSize::new(b.width, b.height));
    if on_screen(window, &b) {
        let _ = window.set_position(PhysicalPosition::new(b.x, b.y));
    }
    if b.maximized {
        let _ = window.maximize();
    }
}

/// Note la géométrie courante. Maximisée, on garde les dernières bornes normales
/// et on lève seulement le drapeau ; sinon on relève taille intérieure + position
/// extérieure (le couple qui se restaure sans dériver de lancement en lancement).
pub fn track(window: &WebviewWindow, tracker: &Tracker) {
    let maximized = window.is_maximized().unwrap_or(false);
    let mut slot = tracker.0.lock().unwrap();
    if maximized {
        let mut b = slot.take().unwrap_or_else(|| current(window));
        b.maximized = true;
        *slot = Some(b);
    } else {
        *slot = Some(current(window));
    }
}

/// Écrit les bornes mémorisées. Appelé une fois, à la fermeture — on lit l'état
/// en mémoire, jamais la fenêtre (qui peut déjà être en train de disparaître).
pub fn persist(tracker: &Tracker) {
    let slot = tracker.0.lock().unwrap();
    if let (Some(b), Some(path)) = (*slot, file()) {
        if let Ok(json) = serde_json::to_string_pretty(&b) {
            let _ = std::fs::write(path, json);
        }
    }
}

fn current(window: &WebviewWindow) -> Bounds {
    let size = window.inner_size().unwrap_or(PhysicalSize::new(1100, 720));
    let pos = window.outer_position().unwrap_or(PhysicalPosition::new(0, 0));
    Bounds { x: pos.x, y: pos.y, width: size.width, height: size.height, maximized: false }
}

/// La fenêtre est-elle visible ? On teste le milieu de sa barre de titre : c'est
/// ce que l'utilisateur doit pouvoir attraper.
fn on_screen(window: &WebviewWindow, b: &Bounds) -> bool {
    let Ok(monitors) = window.available_monitors() else {
        return true;
    };
    if monitors.is_empty() {
        return true;
    }
    let cx = b.x + b.width as i32 / 2;
    let top = b.y + 24;
    monitors.iter().any(|m| {
        let p = m.position();
        let s = m.size();
        cx >= p.x && cx < p.x + s.width as i32 && top >= p.y && top < p.y + s.height as i32
    })
}
