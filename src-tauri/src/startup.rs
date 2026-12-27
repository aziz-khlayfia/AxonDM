//! Starting with the computer, and what a second start of the app does.
use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_autostart::ManagerExt;

/// The system adds this when it starts AxonDM, which then waits in the tray.
const HIDDEN: &str = "--hidden";

pub(crate) fn is_hidden_start(arguments: &[String]) -> bool {
    arguments.iter().skip(1).any(|argument| argument == HIDDEN)
}

pub(crate) fn show_window<R: Runtime>(app: &AppHandle<R>) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// One copy at a time: a second one could not reach the browser. It must be the first plugin.
pub(crate) fn single_instance<R: Runtime>() -> tauri::plugin::TauriPlugin<R> {
    tauri_plugin_single_instance::init(|app, arguments, _directory| {
        if !is_hidden_start(&arguments) {
            show_window(app);
        }
    })
}

pub(crate) fn autostart<R: Runtime>() -> tauri::plugin::TauriPlugin<R> {
    tauri_plugin_autostart::Builder::new().arg(HIDDEN).build()
}

/// The system decides, because people can also change this in its own settings.
pub(crate) fn is_enabled(app: &AppHandle) -> bool {
    !tauri::is_dev() && app.autolaunch().is_enabled().unwrap_or(false)
}

pub(crate) fn set_enabled(app: &AppHandle, enabled: bool) -> Result<(), String> {
    if enabled == is_enabled(app) {
        return Ok(());
    }
    if tauri::is_dev() {
        // A development build has no window content without its server.
        return Err("Only the installed app can start with the computer".into());
    }
    let autolaunch = app.autolaunch();
    let result = if enabled {
        autolaunch.enable()
    } else {
        autolaunch.disable()
    };
    result.map_err(|error| format!("Could not change the start with the computer: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_argument_of_the_system_hides_the_window() {
        let start = |arguments: &[&str]| {
            is_hidden_start(&arguments.iter().map(|a| a.to_string()).collect::<Vec<_>>())
        };
        assert!(start(&["axondm", "--hidden"]));
        assert!(!start(&["axondm"]));
        assert!(!start(&["--hidden"]));
        assert!(!start(&["axondm", "--hidden-files"]));
    }
}
