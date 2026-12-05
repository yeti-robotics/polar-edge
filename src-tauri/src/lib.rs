//! Flash Freeze: pull robot logs off the roboRIO or Systemcore, keep them in
//! the team's shared Drive, and find them fast.

pub mod download;
pub mod drive;
pub mod error;
pub mod index;
pub mod logmeta;
pub mod queue;
pub mod robot;
pub mod sources;
pub mod sync;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .run(tauri::generate_context!())
        .expect("error while running Flash Freeze");
}
