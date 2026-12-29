mod app_update;
mod artifacts;
mod availability;
mod bridge;
mod commands;
mod ffmpeg;
mod file_download;
mod jobs;
mod media_url;
mod models;
mod net;
mod persistence;
mod playlist;
mod process;
mod startup;
mod tool_setup;
mod tools;
mod tracks;
mod transfer;
mod util;
mod video_download;
mod workspace;
mod ytdlp;

use models::{Download, Engine, Settings};
use std::{path::PathBuf, sync::atomic::Ordering};
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    Manager, WindowEvent,
};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(startup::single_instance())
        .plugin(tauri_plugin_notification::init())
        .plugin(startup::autostart())
        .manage(Engine::default())
        .setup(|app| {
            let data_dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&data_dir)?;
            tools::set_managed_directory(app.path().app_local_data_dir()?.join("tools"));
            let state = app.state::<Engine>();
            let settings_path = data_dir.join("settings.json");
            let first_run = !settings_path.exists();
            let mut settings = std::fs::read(&settings_path)
                .ok()
                .and_then(|v| serde_json::from_slice::<Settings>(&v).ok())
                .unwrap_or_default();
            if settings.default_directory.trim().is_empty() {
                settings.default_directory = util::download_directory(app.handle())?
                    .to_string_lossy()
                    .into_owned();
            }
            let normalized = settings.normalized();
            if first_run && !tauri::is_dev() {
                let _ = startup::set_enabled(app.handle(), normalized.start_with_system);
                let _ = tauri::async_runtime::block_on(persistence::persist_settings(
                    app.handle(),
                    &normalized,
                ));
            }
            tauri::async_runtime::block_on(state.apply_settings(normalized));
            if let Ok(data) = std::fs::read(data_dir.join("downloads.json")) {
                if let Ok(mut rows) = serde_json::from_slice::<Vec<Download>>(&data) {
                    for row in &mut rows {
                        if row.is_active() {
                            row.status = "Interrupted".into();
                            row.speed = 0;
                            row.eta = None;
                        }
                        // Older versions stored site cookies here; drop them.
                        row.headers = net::safe_headers(row.headers.take());
                        if row.video_job && row.total == Some(1000) {
                            let old_output =
                                PathBuf::from(&row.path).join(format!("{}.mp4", row.name));
                            if let Ok(metadata) = std::fs::metadata(old_output) {
                                row.downloaded = metadata.len();
                                row.total = Some(metadata.len());
                            } else {
                                row.downloaded = 0;
                                row.total = None;
                            }
                            row.speed = 0;
                            row.eta = None;
                        }
                    }
                    *tauri::async_runtime::block_on(state.items.lock()) = rows;
                }
            }
            let open = MenuItem::with_id(app, "open", "Open AxonDM", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit AxonDM", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &quit])?;
            app.manage(commands::TrayMenu { open, quit });
            let icon = app
                .default_window_icon()
                .cloned()
                .ok_or("missing app icon")?;
            TrayIconBuilder::new()
                .icon(icon)
                .menu(&menu)
                .tooltip("AxonDM")
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "open" => {
                        startup::show_window(app);
                    }
                    "quit" => {
                        app.state::<Engine>()
                            .quit_requested
                            .store(true, Ordering::Relaxed);
                        app.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        startup::show_window(tray.app_handle());
                    }
                })
                .build(app)?;
            if !startup::is_hidden_start(&std::env::args().collect::<Vec<_>>()) {
                startup::show_window(app.handle());
            }
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let listener = match tokio::net::TcpListener::bind("127.0.0.1:17321").await {
                    Ok(v) => {
                        let _ = bridge::STATUS.set(Ok(()));
                        v
                    }
                    Err(e) => {
                        eprintln!("Browser bridge unavailable: {e}");
                        let _ = bridge::STATUS.set(Err(e.kind()));
                        return;
                    }
                };
                loop {
                    if let Ok((stream, _)) = listener.accept().await {
                        let h = handle.clone();
                        tauri::async_runtime::spawn(async move {
                            // Drop clients that never finish. Checking a video takes a while.
                            let limit = std::time::Duration::from_secs(60);
                            let _ =
                                tokio::time::timeout(limit, bridge::handle_bridge(stream, h)).await;
                        });
                    }
                }
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let engine = window.state::<Engine>();
                if engine.close_to_tray.load(Ordering::Relaxed)
                    && !engine.quit_requested.load(Ordering::Relaxed)
                {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_downloads,
            commands::get_settings,
            commands::save_settings,
            commands::announce_language,
            file_download::resolve_download_filename,
            file_download::start_download,
            video_download::start_video_download,
            ytdlp::query_formats,
            commands::pause_download,
            commands::resume_download,
            commands::stop_download,
            commands::prioritize_download,
            commands::remove_downloads,
            commands::move_downloads,
            commands::open_download_file,
            commands::open_download_folder,
            commands::check_tools,
            tool_setup::install_tool,
            tool_setup::cancel_tool_setup,
            tool_setup::check_ytdlp_update,
            app_update::check_app_update,
            app_update::open_release_page,
            commands::get_parts,
            commands::temp_folder_info,
            commands::choose_download_directory
        ])
        .build(tauri::generate_context!())
        .expect("error while running AxonDM")
        .run(|_app, _event| {
            // A click on the dock icon while the window is hidden.
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = _event {
                startup::show_window(_app);
            }
        });
}
