mod commands;
mod inventory;
mod registry;
mod shortcuts;

use tauri::Manager;

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            commands::list_programs,
            commands::load_icons,
            commands::open_registry_key,
        ])
        .run(tauri::generate_context!())
        .expect("erreur au lancement d'exérèse")
}
