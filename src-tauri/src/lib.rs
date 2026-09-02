mod appdata;
mod commands;
mod firstrun;
mod forced;
mod inventory;
mod log;
mod process;
mod registry;
mod remove;
mod scan;
mod settings;
mod shortcuts;
mod uninstall;
mod version_info;
mod window_state;

use tauri::Manager;

pub fn run() {
    // Branche headless de reprise élevée : `exerese.exe --elevated-op <dossier>`.
    // Détectée avant toute construction Tauri — donc hors plugin d'instance
    // unique, ce qui laisse l'instance GUI en place pendant que la relance
    // rejoue les items en zone machine et réécrit le journal.
    if let Some(op_dir) = elevated_op_arg() {
        let failed = remove::replay_from_dir(std::path::Path::new(&op_dir)).is_err();
        std::process::exit(failed as i32);
    }

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(window_state::Tracker::default())
        .setup(|app| {
            log::line(&format!("exérèse {} démarré", env!("CARGO_PKG_VERSION")));
            if let Some(window) = app.get_webview_window("main") {
                window_state::restore(&window);
                // Tenir les bornes à jour au fil des déplacements / redimensionnements ;
                // l'écriture disque, elle, n'arrive qu'à la fermeture (cf. RunEvent).
                let tracker = app.state::<window_state::Tracker>().inner().clone();
                let watched = window.clone();
                window.on_window_event(move |event| {
                    if matches!(event, tauri::WindowEvent::Resized(_) | tauri::WindowEvent::Moved(_)) {
                        window_state::track(&watched, &tracker);
                    }
                });
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::list_programs,
            commands::load_icons,
            commands::open_registry_key,
            commands::start_uninstall,
            commands::is_removed,
            commands::scan_snapshot,
            commands::scan_installed,
            commands::scan_path,
            commands::directory_size,
            commands::processes_in_dir,
            commands::close_process,
            commands::perform_removal,
            commands::undo_operation,
            commands::elevate_operation,
            commands::list_operations,
            commands::open_recycle_bin,
            commands::open_logs_dir,
            settings::get_settings,
            settings::set_settings,
            firstrun::trust_pending,
            firstrun::acknowledge_trust,
        ])
        .build(tauri::generate_context!())
        .expect("erreur au lancement d'exérèse")
        .run(|app, event| {
            if let tauri::RunEvent::ExitRequested { .. } = event {
                window_state::persist(app.state::<window_state::Tracker>().inner());
            }
        });
}

/// Extrait le dossier d'opération de `--elevated-op <dossier>` s'il est présent.
fn elevated_op_arg() -> Option<String> {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == remove::ELEVATED_OP_FLAG {
            return args.next().filter(|s| !s.is_empty());
        }
    }
    None
}

#[cfg(test)]
pub(crate) mod testlock {
    use std::sync::{Mutex, MutexGuard, OnceLock};

    /// Sérialise les tests qui touchent l'état global du processus (COM shell,
    /// GDI+, registre) : cargo les lance en parallèle, or à forte concurrence
    /// ces API partagent un état de processus fragile. Le produit, lui, n'en
    /// fait tourner qu'une opération système à la fois.
    pub fn serial() -> MutexGuard<'static, ()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(())).lock().unwrap_or_else(|e| e.into_inner())
    }
}
