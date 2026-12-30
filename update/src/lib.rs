//! Updates, for the clients and the relays alike.
//!
//! Every release carries a manifest, `tutti-update.txt`: the version and, for
//! each file, its name, its size and its SHA-256. The manifest is signed with
//! an Ed25519 key whose private half never leaves the publisher's computer;
//! the public half is `PUBLIC_KEY` below. A manifest that is not signed by it,
//! a file whose print differs: nothing is installed.
//!
//!   sig=<signature of everything after this line, in hex>
//!   tutti=1
//!   version=0.8.0
//!   asset=<target> TAB <file> TAB <sha256> TAB <size>
//!   note=<one line of what this version brings>   (any number, optional)
//!
//! Targets: `win:tutti.exe` (one per program), `linux:x86_64` (the tar.gz),
//! `mac:Tutti.app` (the zip of the bundle), `android` (the APK).
//!
//! Where the program cannot replace itself (a system package, a container, a
//! phone), it only says that a version is out and gives the link.

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

/// The public half of the key that signs the releases.
pub const PUBLIC_KEY: &str = "4361526704c6fbb7c9f476c31c291f74b36634c05eae0726509208e4408f72f9";
const RELEASES: &str = "https://github.com/benasterisk/tutti/releases";
/// Where a person is sent when the program cannot update itself.
pub const PAGE: &str = "https://tutti.openmindlab.fr/telecharger.html";
const CHECK_EVERY: Duration = Duration::from_secs(6 * 3600);
/// After a check that could not reach the server: sooner, then less and less often.
const RETRY_AFTER: [u64; 3] = [120, 600, 1800];
const HISTORY_KEPT: usize = 30;
const MAX_FILE: u64 = 200 << 20;
/// The exit code by which a relay tells the window that keeps it: start again, I am updated.
pub const RESTART_CODE: i32 = 75;
const PROGRAMS: [&str; 4] = ["tutti", "tutti-cli", "tutti-relais", "tutti-server"];

pub struct Asset {
    pub target: String,
    pub file: String,
    pub sha256: String,
    pub size: u64,
}

pub struct Manifest {
    pub version: String,
    pub assets: Vec<Asset>,
    /// What the version brings, a line each (in English).
    pub notes: Vec<String>,
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    let t = text.trim();
    (t.len() % 2 == 0).then(|| (0..t.len()).step_by(2).map(|i| u8::from_str_radix(t.get(i..i + 2)?, 16).ok()).collect::<Option<Vec<u8>>>())?
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Reads a manifest; `None` unless it is signed by `key`.
pub fn parse(text: &str, key: &str) -> Option<Manifest> {
    let (first, body) = text.split_once('\n')?;
    let sig = Signature::from_slice(&unhex(first.trim_end().strip_prefix("sig=")?)?).ok()?;
    let key = VerifyingKey::from_bytes(&unhex(key)?.try_into().ok()?).ok()?;
    key.verify(body.as_bytes(), &sig).ok()?;
    let mut m = Manifest { version: String::new(), assets: Vec::new(), notes: Vec::new() };
    for line in body.lines() {
        match line.split_once('=') {
            Some(("version", v)) => m.version = v.trim().to_string(),
            Some(("asset", v)) => {
                let p: Vec<&str> = v.split('\t').collect();
                // A file name and nothing else: it ends an address.
                if p.len() == 4 && !p[1].is_empty() && p[1].chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) {
                    m.assets.push(Asset { target: p[0].into(), file: p[1].into(), sha256: p[2].to_lowercase(), size: p[3].trim().parse().ok()? });
                }
            }
            Some(("note", v)) if m.notes.len() < 12 && !v.trim().is_empty() => m.notes.push(v.trim().chars().take(240).collect()),
            _ => {}
        }
    }
    numbers(&m.version).map(|_| m)
}

fn numbers(version: &str) -> Option<Vec<u32>> {
    let v: Option<Vec<u32>> = version.split('.').map(|n| n.parse().ok()).collect();
    v.filter(|v| !v.is_empty() && v.len() <= 4)
}

/// Is version `a` after version `b`?
pub fn newer(a: &str, b: &str) -> bool {
    match (numbers(a), numbers(b)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

// ───────────────────────── for the publisher ─────────────────────────

/// Makes a key; returns (private, public) in hex.
pub fn new_key() -> (String, String) {
    let mut seed = [0u8; 32];
    getrandom::getrandom(&mut seed).expect("random");
    let key = SigningKey::from_bytes(&seed);
    (hex(&seed), hex(key.verifying_key().as_bytes()))
}

/// Puts the signature line in front of a manifest body.
pub fn sign(body: &str, private: &str) -> Option<String> {
    let key = SigningKey::from_bytes(&unhex(private)?.try_into().ok()?);
    Some(format!("sig={}\n{body}", hex(&key.sign(body.as_bytes()).to_bytes())))
}

pub fn public_of(private: &str) -> Option<String> {
    Some(hex(SigningKey::from_bytes(&unhex(private)?.try_into().ok()?).verifying_key().as_bytes()))
}

// ───────────────────────── what this program can do ─────────────────────────

/// How this copy of the program is replaced.
enum Plan {
    /// It is not: a link is shown.
    Manual(String),
    /// Windows: each program of the folder is a file of the release.
    Files(PathBuf, Vec<(String, usize)>),
    /// Linux: the programs of the folder come out of the tar.gz.
    Tar(PathBuf, usize),
    /// macOS: the whole bundle comes out of the zip.
    Bundle(PathBuf, usize),
}

fn writable(dir: &Path) -> bool {
    let probe = dir.join(".tutti-update-probe");
    let ok = std::fs::write(&probe, b"").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

fn base() -> Option<String> {
    std::env::var("TUTTI_UPDATE").ok().filter(|v| !v.is_empty())
}

fn address(version: &str, file: &str) -> String {
    match base() {
        Some(b) => format!("{}/{file}", b.trim_end_matches('/')),
        None => format!("{RELEASES}/download/v{version}/{file}"),
    }
}

fn plan(m: &Manifest, exe: &Path) -> Plan {
    let find = |target: &str| m.assets.iter().position(|a| a.target == target);
    let manual = Plan::Manual(PAGE.to_string());
    if cfg!(target_os = "android") {
        return match find("android") {
            Some(i) => Plan::Manual(address(&m.version, &m.assets[i].file)),
            None => manual,
        };
    }
    let Some(dir) = exe.parent() else { return manual };
    if cfg!(windows) {
        let mut files = Vec::new();
        for p in PROGRAMS {
            let name = format!("{p}.exe");
            if dir.join(&name).is_file() {
                match find(&format!("win:{name}")) {
                    Some(i) => files.push((name, i)),
                    // A program of the folder that the release does not hold would be left behind.
                    None => return manual,
                }
            }
        }
        let own = exe.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        return if files.iter().any(|(n, _)| *n == own) && writable(dir) { Plan::Files(dir.into(), files) } else { manual };
    }
    if cfg!(target_os = "macos") {
        // …/Tutti.app/Contents/MacOS/tutti
        let bundle = dir.parent().and_then(|c| c.parent()).filter(|b| b.extension().map(|e| e == "app").unwrap_or(false));
        let found = bundle.and_then(|b| Some((b, find(&format!("mac:{}", b.file_name()?.to_string_lossy()))?)));
        return match found {
            Some((b, i)) if b.parent().map(writable).unwrap_or(false) => Plan::Bundle(b.into(), i),
            _ => manual,
        };
    }
    match find(&format!("linux:{}", std::env::consts::ARCH)) {
        Some(i) if writable(dir) => Plan::Tar(dir.into(), i),
        _ => manual,
    }
}

// ───────────────────────── the state, and the watch ─────────────────────────

#[derive(Default)]
struct State {
    exe: PathBuf,
    manifest: Option<Manifest>,
    /// "" (nothing new), "auto" (one click) or "manual" (a link).
    mode: &'static str,
    link: String,
    /// "", "busy", "done" or "failed".
    phase: &'static str,
    /// When the last check ended (seconds since 1970; 0: none yet), and why it failed ("" if it did not).
    checked: u64,
    error: String,
    checking: bool,
    /// The updates installed on this computer, oldest first.
    history: Vec<Past>,
}

/// One update in the history of this computer.
#[derive(Clone)]
struct Past {
    at: u64,
    from: String,
    to: String,
    ok: bool,
    /// The notes of the version, or why it failed.
    detail: String,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
/// Wakes the watch before its time (`check_now`).
static WAKE: Mutex<Option<std::sync::mpsc::Sender<()>>> = Mutex::new(None);

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Where the history is kept: with the person's data, not with the program (which is replaced).
fn history_file() -> Option<PathBuf> {
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let dir = if cfg!(windows) {
        var("APPDATA")?.join("Tutti")
    } else if cfg!(target_os = "macos") {
        var("HOME")?.join("Library/Application Support/Tutti")
    } else if cfg!(target_os = "android") {
        return None;
    } else {
        var("XDG_DATA_HOME").or_else(|| Some(var("HOME")?.join(".local/share")))?.join("tutti")
    };
    Some(dir.join("updates.txt"))
}

fn read_history() -> Vec<Past> {
    let text = history_file().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
    let mut all: Vec<Past> = text
        .lines()
        .filter_map(|l| {
            let p: Vec<&str> = l.splitn(5, '\t').collect();
            (p.len() == 5).then(|| Some(Past { at: p[0].parse().ok()?, from: p[1].into(), to: p[2].into(), ok: p[3] == "ok", detail: p[4].into() }))?
        })
        .collect();
    let extra = all.len().saturating_sub(HISTORY_KEPT);
    all.drain(..extra);
    all
}

fn remember(past: Past) {
    let mut guard = STATE.lock().unwrap();
    let Some(st) = guard.as_mut() else { return };
    st.history.push(past);
    let extra = st.history.len().saturating_sub(HISTORY_KEPT);
    st.history.drain(..extra);
    let Some(file) = history_file() else { return };
    let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ");
    let text: String = st.history.iter().map(|p| format!("{}\t{}\t{}\t{}\t{}\n", p.at, clean(&p.from), clean(&p.to), if p.ok { "ok" } else { "failed" }, clean(&p.detail))).collect();
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(file, text);
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).timeout(Duration::from_secs(600)).user_agent("tutti-update").build()
}

/// A request, tried three times: on some networks the first connection after a pause
/// goes nowhere (seen: 11 s, then "timed out"), and the next one passes at once.
fn get(url: &str) -> Result<ureq::Response, String> {
    let mut last = String::new();
    for pause in [0, 2, 5] {
        std::thread::sleep(Duration::from_secs(pause));
        match agent().get(url).call() {
            Ok(r) => return Ok(r),
            // The server answered "no": asking again changes nothing.
            Err(ureq::Error::Status(code, _)) => return Err(format!("{url}: status {code}")),
            Err(e) => last = e.to_string(),
        }
    }
    Err(last)
}

/// The manifest of the latest release if it is newer than this program; an error if the
/// server could not be reached or its answer is not signed by the publisher.
fn fetch_manifest() -> Result<Option<Manifest>, String> {
    let url = match base() {
        Some(b) => format!("{}/tutti-update.txt", b.trim_end_matches('/')),
        None => format!("{RELEASES}/latest/download/tutti-update.txt"),
    };
    let mut text = String::new();
    get(&url)?.into_reader().take(64 << 10).read_to_string(&mut text).map_err(|e| e.to_string())?;
    let m = parse(&text, PUBLIC_KEY).ok_or("the manifest is not signed by the publisher")?;
    Ok(Some(m).filter(|m| newer(&m.version, env!("CARGO_PKG_VERSION"))))
}

/// Starts looking for a new version, now and every few hours. TUTTI_UPDATE=off: never.
pub fn watch() {
    let exe = std::env::current_exe().unwrap_or_default();
    // What an earlier update left behind (Windows cannot delete a running program).
    if let Some(dir) = exe.parent() {
        for p in PROGRAMS {
            let _ = std::fs::remove_file(dir.join(format!("{p}.exe.old")));
            let _ = std::fs::remove_file(dir.join(format!("{p}.exe.new")));
        }
    }
    *STATE.lock().unwrap() = Some(State { exe: exe.clone(), history: read_history(), ..State::default() });
    if base().as_deref() == Some("off") {
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    *WAKE.lock().unwrap() = Some(tx);
    std::thread::spawn(move || {
        let mut failures = 0;
        std::thread::sleep(Duration::from_secs(3));
        loop {
            if let Some(st) = STATE.lock().unwrap().as_mut() {
                st.checking = true;
            }
            let found = fetch_manifest();
            if let Some(st) = STATE.lock().unwrap().as_mut() {
                (st.checking, st.checked) = (false, now());
                st.error = found.as_ref().err().cloned().unwrap_or_default();
                match &found {
                    Err(e) => println!("update: check failed ({e})"),
                    Ok(_) => {}
                }
                if let Ok(Some(m)) = found {
                    let (mode, link) = match plan(&m, &exe) {
                        Plan::Manual(link) => ("manual", link),
                        _ => ("auto", String::new()),
                    };
                    if st.phase != "busy" && st.phase != "done" {
                        if st.manifest.as_ref().map(|old| old.version != m.version).unwrap_or(true) {
                            println!("update: version {} is out ({mode})", m.version);
                        }
                        (st.manifest, st.mode, st.link) = (Some(m), mode, link);
                    }
                    failures = 0;
                } else if found.is_ok() {
                    failures = 0;
                } else {
                    failures += 1;
                }
            }
            let wait = if failures == 0 { CHECK_EVERY } else { Duration::from_secs(RETRY_AFTER[(failures - 1).min(RETRY_AFTER.len() - 1)]) };
            // Until the next check, or until someone asks for one.
            let _ = rx.recv_timeout(wait);
            while rx.try_recv().is_ok() {}
        }
    });
}

/// Looks for a new version now instead of at the next round.
pub fn check_now() {
    if let Some(tx) = WAKE.lock().unwrap().as_ref() {
        let _ = tx.send(());
    }
}

/// (the version that is out, mode, phase, link): what the pages show.
pub fn status() -> (Option<String>, &'static str, &'static str, String) {
    match STATE.lock().unwrap().as_ref() {
        Some(st) => (st.manifest.as_ref().map(|m| m.version.clone()), st.mode, st.phase, st.link.clone()),
        None => (None, "", "", String::new()),
    }
}

/// Everything the pages show about updates: this version, the one that is out and its
/// notes, the last check, and the updates installed on this computer (latest first).
pub fn status_json() -> String {
    let guard = STATE.lock().unwrap();
    let Some(st) = guard.as_ref() else { return "null".into() };
    let history: Vec<serde_json::Value> = st
        .history
        .iter()
        .rev()
        .map(|p| serde_json::json!({"at": p.at, "from": p.from, "to": p.to, "ok": p.ok, "detail": p.detail}))
        .collect();
    serde_json::json!({
        "current": env!("CARGO_PKG_VERSION"),
        "latest": st.manifest.as_ref().map(|m| m.version.clone()),
        "notes": st.manifest.as_ref().map(|m| m.notes.clone()).unwrap_or_default(),
        "mode": st.mode,
        "phase": st.phase,
        "link": st.link,
        "watching": WAKE.lock().unwrap().is_some(),
        "checking": st.checking,
        "checked": st.checked,
        "error": st.error,
        "history": history,
    })
    .to_string()
}

fn download(asset: &Asset, version: &str, to: &Path) -> Result<(), String> {
    if asset.size > MAX_FILE {
        return Err("file too large".into());
    }
    // A transfer cut on the way is asked again; a file that is whole but wrong is not.
    let mut bytes = Vec::new();
    let mut cut = String::new();
    for _ in 0..3 {
        bytes = Vec::with_capacity(asset.size as usize);
        match get(&address(version, &asset.file))?.into_reader().take(asset.size + 1).read_to_end(&mut bytes) {
            Ok(_) => {
                cut.clear();
                break;
            }
            Err(e) => cut = e.to_string(),
        }
    }
    if !cut.is_empty() {
        return Err(format!("{}: {cut}", asset.file));
    }
    if bytes.len() as u64 != asset.size || hex(&Sha256::digest(&bytes)) != asset.sha256 {
        return Err(format!("{}: not the published file", asset.file));
    }
    std::fs::write(to, bytes).map_err(|e| format!("{}: {e}", to.display()))
}

fn run(program: &str, args: &[&std::ffi::OsStr]) -> Result<(), String> {
    match std::process::Command::new(program).args(args).status() {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("{program}: {s}")),
        Err(e) => Err(format!("{program}: {e}")),
    }
}

fn install(m: &Manifest, exe: &Path) -> Result<(), String> {
    let io = |e: std::io::Error| e.to_string();
    match plan(m, exe) {
        Plan::Manual(_) => Err("not replaceable here".into()),
        Plan::Files(dir, files) => {
            // Everything is fetched and checked before anything is touched.
            for (name, i) in &files {
                if let Err(e) = download(&m.assets[*i], &m.version, &dir.join(format!("{name}.new"))) {
                    for (name, _) in &files {
                        let _ = std::fs::remove_file(dir.join(format!("{name}.new")));
                    }
                    return Err(e);
                }
            }
            for (name, _) in &files {
                let (now, old) = (dir.join(name), dir.join(format!("{name}.old")));
                let _ = std::fs::remove_file(&old);
                std::fs::rename(&now, &old).map_err(io)?;
                std::fs::rename(dir.join(format!("{name}.new")), &now).map_err(io)?;
            }
            Ok(())
        }
        Plan::Tar(dir, i) => {
            let (file, out) = (dir.join(".tutti-update.tar.gz"), dir.join(".tutti-update"));
            let _ = std::fs::remove_dir_all(&out);
            std::fs::create_dir_all(&out).map_err(io)?;
            download(&m.assets[i], &m.version, &file)?;
            let done = run("tar", &["-xzf".as_ref(), file.as_os_str(), "-C".as_ref(), out.as_os_str(), "--strip-components=1".as_ref()]).and_then(|_| {
                if !out.join(exe.file_name().unwrap_or_default()).is_file() {
                    return Err("this program is not in the archive".to_string());
                }
                for p in PROGRAMS {
                    if dir.join(p).is_file() && out.join(p).is_file() {
                        std::fs::rename(out.join(p), dir.join(p)).map_err(io)?;
                    }
                }
                Ok(())
            });
            let _ = std::fs::remove_file(&file);
            let _ = std::fs::remove_dir_all(&out);
            done
        }
        Plan::Bundle(bundle, i) => {
            let parent = bundle.parent().ok_or("no folder")?;
            let name = bundle.file_name().ok_or("no name")?;
            let (file, out, old) = (parent.join(".tutti-update.zip"), parent.join(".tutti-update"), parent.join(".tutti-update-old.app"));
            let _ = std::fs::remove_dir_all(&out);
            let _ = std::fs::remove_dir_all(&old);
            download(&m.assets[i], &m.version, &file)?;
            let done = run("/usr/bin/ditto", &["-x".as_ref(), "-k".as_ref(), file.as_os_str(), out.as_os_str()]).and_then(|_| {
                let fresh = out.join(name);
                if !fresh.join("Contents/MacOS").join(exe.file_name().unwrap_or_default()).is_file() {
                    return Err("this program is not in the archive".to_string());
                }
                std::fs::rename(&bundle, &old).map_err(io)?;
                if let Err(e) = std::fs::rename(&fresh, &bundle) {
                    let _ = std::fs::rename(&old, &bundle);
                    return Err(e.to_string());
                }
                Ok(())
            });
            let _ = std::fs::remove_file(&file);
            let _ = std::fs::remove_dir_all(&out);
            let _ = std::fs::remove_dir_all(&old);
            done
        }
    }
}

/// Fetches the new version and puts it in place of this one. The program still
/// runs the old one until `restart`. False if there was nothing to do or it failed.
pub fn apply() -> bool {
    let (exe, m) = {
        let mut guard = STATE.lock().unwrap();
        let Some(st) = guard.as_mut() else { return false };
        if st.mode != "auto" || st.phase == "busy" || st.phase == "done" {
            return false;
        }
        let Some(m) = st.manifest.take() else { return false };
        st.phase = "busy";
        (st.exe.clone(), m)
    };
    let done = install(&m, &exe);
    let mut guard = STATE.lock().unwrap();
    let st = guard.as_mut().unwrap();
    match &done {
        Ok(()) => println!("update: version {} is in place", m.version),
        Err(e) => println!("update: failed ({e})"),
    }
    st.phase = if done.is_ok() { "done" } else { "failed" };
    let past = Past {
        at: now(),
        from: env!("CARGO_PKG_VERSION").into(),
        to: m.version.clone(),
        ok: done.is_ok(),
        detail: match &done {
            Ok(()) => m.notes.join(" · "),
            Err(e) => e.clone(),
        },
    };
    st.manifest = Some(m);
    drop(guard);
    remember(past);
    done.is_ok()
}

/// Starts the program again, the new one. A relay kept by a window leaves it to the window.
pub fn restart() -> ! {
    if std::env::var("TUTTI_KEEPER").is_ok() {
        std::process::exit(RESTART_CODE);
    }
    relaunch()
}

/// Starts this program again from its file, with the same arguments, and leaves.
pub fn relaunch() -> ! {
    let exe = STATE.lock().unwrap().as_ref().map(|s| s.exe.clone()).filter(|e| !e.as_os_str().is_empty()).or_else(|| std::env::current_exe().ok()).unwrap_or_default();
    let mut cmd = std::process::Command::new(&exe);
    cmd.args(std::env::args_os().skip(1));
    // A program without a window takes the place of the old one: same process for whoever watches it.
    #[cfg(unix)]
    if exe.file_name().map(|n| n == "tutti-server").unwrap_or(false) {
        use std::os::unix::process::CommandExt;
        let e = cmd.exec();
        println!("update: could not start again ({e})");
        std::process::exit(1);
    }
    let _ = cmd.spawn();
    std::process::exit(0)
}

/// Opens the link of the new version in the person's browser (where the program cannot update itself).
pub fn open_link() {
    let link = status().3;
    if !link.starts_with("https://") {
        return;
    }
    #[cfg(windows)]
    let _ = std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", &link]).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(&link).spawn();
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
    let _ = std::process::Command::new("xdg-open").arg(&link).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_or_nothing() {
        let (private, public) = new_key();
        let body = "tutti=1\nversion=1.2.3\nasset=win:tutti.exe\ttutti.exe\tabcd\t12\nasset=x\t../evil\tab\t1\nnote=Fixes the thing\nnote=\n";
        let text = sign(body, &private).unwrap();
        let m = parse(&text, &public).unwrap();
        assert_eq!((m.version.as_str(), m.assets.len(), m.assets[0].size), ("1.2.3", 1, 12));
        assert_eq!(m.notes, ["Fixes the thing"]);
        assert!(parse(&text.replace("1.2.3", "1.2.4"), &public).is_none());
        assert!(parse(&text, &new_key().1).is_none());
        assert!(parse(body, &public).is_none());
    }

    #[test]
    fn versions() {
        assert!(newer("0.8.0", "0.7.9") && newer("0.10.0", "0.9.9") && newer("1.0", "0.9.9"));
        assert!(!newer("0.8.0", "0.8.0") && !newer("0.7.0", "0.8.0") && !newer("x", "0.1"));
    }
}
