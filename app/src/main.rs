#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! Tutti desktop window: a native window showing the console page served by
//! `tutti-ui`. The engine runs in this process; the page only draws.

use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::WindowBuilder;
use wry::{WebContext, WebViewBuilder};

fn data_dir() -> std::path::PathBuf {
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME") {
        return std::path::PathBuf::from(home).join("Library/Application Support/Tutti");
    }
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("XDG_DATA_HOME"))
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("Tutti")
}

fn main() {
    // WebKitGTK shows an empty window with some graphics drivers and in virtual machines
    // unless this is set; it costs nothing where it is not needed.
    #[cfg(target_os = "linux")]
    if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }
    let ui = match tutti_ui::start(4811, "desktop") {
        Ok(ui) => ui,
        Err(e) => {
            eprintln!("Tutti : impossible de démarrer ({e})");
            return;
        }
    };

    // An invitation link (tutti://join?server=…&room=…) given on the command line fills the join form.
    let mut url = ui.url();
    if let Some(query) = std::env::args().find_map(|a| invitation(&a)) {
        url = format!("{url}&{query}");
    }
    let base_url = ui.url();
    register_link_handler();

    let event_loop = EventLoopBuilder::<Ask>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let window = WindowBuilder::new()
        .with_title("Tutti")
        .with_window_icon(window_icon())
        .with_inner_size(LogicalSize::new(1180.0, 780.0))
        .with_min_inner_size(LogicalSize::new(420.0, 560.0))
        .build(&event_loop)
        .expect("fenêtre");

    // Saved settings (the page's local storage) live in the user's data folder.
    let mut context = WebContext::new(Some(data_dir()));
    #[cfg(target_os = "macos")]
    let _menu = mac_menu();
    let builder = WebViewBuilder::with_web_context(&mut context)
        .with_url(url)
        .with_background_color((14, 12, 10, 255))
        // The page asks for the cameras' own window with window.ipc.postMessage("video").
        .with_ipc_handler(move |request| {
            if request.body() == "video" {
                let _ = proxy.send_event(Ask::VideoWindow);
            }
        });
    let webview = attach(builder, &window).expect("vue web");

    let video_url = format!("{}&view=video", ui.url());
    let main_id = window.id();
    // The cameras' window, while it is open.
    let mut video: Option<(tao::window::Window, wry::WebView)> = None;
    if std::env::args().any(|a| a == "--video") {
        let _ = event_loop.create_proxy().send_event(Ask::VideoWindow);
    }

    event_loop.run(move |event, target, control| {
        *control = ControlFlow::Wait;
        match event {
            Event::UserEvent(Ask::VideoWindow) => match &video {
                Some((w, _)) => w.set_focus(),
                None => {
                    let made = WindowBuilder::new()
                        .with_title("Tutti · vidéo")
                        .with_window_icon(window_icon())
                        .with_inner_size(LogicalSize::new(640.0, 500.0))
                        .with_min_inner_size(LogicalSize::new(240.0, 200.0))
                        .build(target);
                    if let Ok(w) = made {
                        let builder = WebViewBuilder::with_web_context(&mut context)
                            .with_url(video_url.clone())
                            .with_background_color((0, 0, 0, 255));
                        let view = attach(builder, &w);
                        if let Ok(view) = view {
                            video = Some((w, view));
                        }
                    }
                }
            },
            // macOS hands an invitation link (tutti://…) to the running application.
            Event::Opened { urls } => {
                if let Some(query) = urls.iter().find_map(|u| invitation(u.as_str())) {
                    let _ = webview.load_url(&format!("{base_url}&{query}"));
                }
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, window_id, .. } => {
                if window_id == main_id {
                    // Leaving the process drops the engine, which says goodbye to the server.
                    *control = ControlFlow::Exit;
                } else {
                    video = None;
                }
            }
            _ => {}
        }
    });
}

/// The icon of the windows and of the task bar (drawn by tools/icons.py).
fn window_icon() -> Option<tao::window::Icon> {
    tao::window::Icon::from_rgba(include_bytes!("../icon-64.rgba").to_vec(), 64, 64).ok()
}

/// Puts the web view in the window. Under Linux it goes into the window's GTK
/// container, the only way that works on Wayland as well as on X11.
fn attach(builder: WebViewBuilder, window: &tao::window::Window) -> wry::Result<wry::WebView> {
    #[cfg(target_os = "linux")]
    {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        match window.default_vbox() {
            Some(vbox) => builder.build_gtk(vbox),
            None => builder.build(window),
        }
    }
    #[cfg(not(target_os = "linux"))]
    builder.build(window)
}

/// The query of an invitation link (tutti://join?server=…&room=…), if it is safe to pass on.
fn invitation(link: &str) -> Option<String> {
    let (_, query) = link.strip_prefix("tutti://")?.split_once('?')?;
    query.chars().all(|c| c.is_ascii_alphanumeric() || "=&%.-_~:+".contains(c)).then(|| query.to_string())
}

/// macOS: without an Edit menu, copy and paste do not work in the page.
#[cfg(target_os = "macos")]
fn mac_menu() -> muda::Menu {
    use muda::{Menu, PredefinedMenuItem, Submenu};
    let menu = Menu::new();
    let app = Submenu::new("Tutti", true);
    let _ = app.append_items(&[
        &PredefinedMenuItem::hide(None),
        &PredefinedMenuItem::hide_others(None),
        &PredefinedMenuItem::separator(),
        &PredefinedMenuItem::quit(None),
    ]);
    let edit = Submenu::new("Edit", true);
    let _ = edit.append_items(&[
        &PredefinedMenuItem::undo(None),
        &PredefinedMenuItem::redo(None),
        &PredefinedMenuItem::separator(),
        &PredefinedMenuItem::cut(None),
        &PredefinedMenuItem::copy(None),
        &PredefinedMenuItem::paste(None),
        &PredefinedMenuItem::select_all(None),
    ]);
    let _ = menu.append_items(&[&app, &edit]);
    menu.init_for_nsapp();
    menu
}

/// What the page may ask of the native shell.
enum Ask {
    VideoWindow,
}

/// Makes Windows open tutti:// links with this program (for the current user only).
#[cfg(windows)]
fn register_link_handler() {
    use std::os::windows::process::CommandExt;
    let Ok(exe) = std::env::current_exe() else { return };
    let command = format!("\"{}\" \"%1\"", exe.display());
    let reg = |args: &[&str]| {
        let _ = std::process::Command::new("reg").args(args).creation_flags(0x0800_0000).output();
    };
    reg(&["add", r"HKCU\Software\Classes\tutti", "/ve", "/d", "URL:Tutti", "/f"]);
    reg(&["add", r"HKCU\Software\Classes\tutti", "/v", "URL Protocol", "/d", "", "/f"]);
    reg(&["add", r"HKCU\Software\Classes\tutti\shell\open\command", "/ve", "/d", &command, "/f"]);
}
#[cfg(not(windows))]
fn register_link_handler() {}
