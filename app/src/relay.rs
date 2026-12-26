#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! The relay with a window: starts `tutti-server` (found next to this program)
//! without a console and shows its administration page. Closing the window
//! stops the relay.

use std::path::PathBuf;
use std::process::{Child, Command};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::ControlFlow;
use tao::window::WindowBuilder;
use wry::{WebContext, WebViewBuilder};

fn folder() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(PathBuf::from)).unwrap_or_default()
}

/// Where this user's settings live (on macOS the program's own folder is inside a
/// signed bundle and must not be written to).
fn settings_dir() -> PathBuf {
    if cfg!(target_os = "macos") {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join("Library/Application Support/Tutti");
        }
    }
    if cfg!(windows) {
        return std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("Tutti");
    }
    // Linux and the others: the XDG data folder.
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(std::env::temp_dir)
        .join("Tutti")
}

/// The administration password: kept in a file (next to the program on Windows), so the
/// page can also be opened in a browser on this computer; made at random the first time.
fn password() -> String {
    // On Windows the program sits in a folder of the user's; elsewhere it is installed read-only.
    let dir = if cfg!(windows) { folder() } else { settings_dir() };
    let _ = std::fs::create_dir_all(&dir);
    let file = dir.join("relais-motdepasse.txt");
    if let Ok(text) = std::fs::read_to_string(&file) {
        let text = text.trim().to_string();
        if !text.is_empty() {
            return text;
        }
    }
    use std::hash::{BuildHasher, Hasher};
    let mut made = String::new();
    while made.len() < 14 {
        let h = std::collections::hash_map::RandomState::new().build_hasher().finish();
        made.push_str(&format!("{h:x}"));
    }
    made.truncate(14);
    let _ = std::fs::write(&file, &made);
    made
}

fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= c.len() { T[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

fn start_server(password: &str, admin_port: u16) -> std::io::Result<Child> {
    let mut cmd = Command::new(folder().join(if cfg!(windows) { "tutti-server.exe" } else { "tutti-server" }));
    cmd.env("TUTTI_PORT", std::env::var("TUTTI_PORT").unwrap_or_else(|_| "4800".into()))
        .env("TUTTI_ADMIN_PASSWORD", password)
        .env("TUTTI_ADMIN_BIND", "127.0.0.1")
        // Where the relay keeps what its keeper decides (public or private, its name).
        .env("TUTTI_SETTINGS", settings_dir().join("relais-reglages.txt"))
        .env("TUTTI_ADMIN_PORT", admin_port.to_string())
        // Once updated, the relay leaves with a code and this window starts everything again.
        .env("TUTTI_KEEPER", "window");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // no console window
    }
    cmd.spawn()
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

// The relay's texts in every language (the same file as the relay's page).
const LANG: &str = include_str!("../../server/src/admin_lang.js");

/// A page that says, in the user's language, why the relay did not start.
fn message(key: &str, detail: &str) -> String {
    format!(
        "<body style='margin:0;display:grid;place-items:center;height:100vh;background:#0e0c0a;color:#ece3d3;\
         font:18px Bahnschrift,sans-serif;text-align:center;padding:24px'><div><b style='color:#ffb454;letter-spacing:.2em'>TUTTI</b><p id='m'></p></div>\
         <script>{LANG}</script><script>const L = window.TUTTI_RELAY_LANG, codes = Object.keys(L); let lang = 'en';\
         for (const w of navigator.languages || [navigator.language]) {{ const b = String(w).toLowerCase().split('-')[0];\
         const hit = L[w] ? w : codes.find((c) => c.toLowerCase().split('-')[0] === b); if (hit) {{ lang = hit; break; }} }}\
         document.documentElement.dir = lang === 'ar' ? 'rtl' : 'ltr'; document.title = L[lang].title || L.en.title;\
         document.getElementById('m').textContent = (L[lang][{key:?}] || L.en[{key:?}]).replace('{{0}}', {detail:?});</script></body>"
    )
}

fn main() {
    linux_webkit();
    let password = password();
    let admin_port = 4880;
    let auth = format!("Basic {}", base64(format!("admin:{password}").as_bytes()));
    let mut server = start_server(&password, admin_port);
    // A relay already running, a busy port: the server stops at once.
    std::thread::sleep(std::time::Duration::from_millis(500));
    let trouble = match server.as_mut() {
        Err(e) => Some(message("err_missing", &e.to_string())),
        Ok(child) => match child.try_wait() {
            Ok(Some(_)) => Some(message("err_busy", "")),
            _ => None,
        },
    };

    // The page tells its title, in the user's language; the window takes it.
    let event_loop = tao::event_loop::EventLoopBuilder::<String>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let window = WindowBuilder::new()
        .with_title("Tutti · relais")
        .with_window_icon(tao::window::Icon::from_rgba(include_bytes!("../icon-64.rgba").to_vec(), 64, 64).ok())
        .with_inner_size(LogicalSize::new(980.0, 680.0))
        .with_min_inner_size(LogicalSize::new(420.0, 420.0))
        .build(&event_loop)
        .expect("fenêtre");
    let data = settings_dir().join("relais");
    let mut context = WebContext::new(Some(data));
    let builder = WebViewBuilder::with_web_context(&mut context)
        .with_background_color((14, 12, 10, 255))
        .with_document_title_changed_handler(move |title| {
            let _ = proxy.send_event(title);
        });
    let builder = match &trouble {
        Some(page) => builder.with_html(page.clone()),
        None => {
            builder
                // The page's own requests carry the password too (see admin.html).
                .with_initialization_script(&format!("window.TUTTI_AUTH = {auth:?};"))
                .with_url(format!("http://127.0.0.1:{admin_port}/"))
        }
    };
    let _webview = attach(builder, &window).expect("vue web");

    let mut server = server.ok();
    event_loop.run(move |event, _, control| {
        *control = ControlFlow::WaitUntil(std::time::Instant::now() + std::time::Duration::from_millis(500));
        // The relay has just updated itself and this program with it: start again, the new one.
        if let Some(Ok(Some(status))) = server.as_mut().map(|c| c.try_wait()) {
            if status.code() == Some(tutti_update::RESTART_CODE) {
                tutti_update::relaunch();
            }
            server = None;
        }
        if let Event::UserEvent(title) = &event {
            if title.starts_with("Tutti") {
                window.set_title(title);
            }
        }
        if let Event::WindowEvent { event: WindowEvent::CloseRequested, .. } = event {
            if let Some(child) = server.as_mut() {
                let _ = child.kill();
                let _ = child.wait();
            }
            *control = ControlFlow::Exit;
        }
    });
}

/// WebKitGTK shows an empty window with some graphics drivers and in virtual machines
/// unless this is set; it costs nothing where it is not needed.
fn linux_webkit() {
    #[cfg(target_os = "linux")]
    if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }
}
