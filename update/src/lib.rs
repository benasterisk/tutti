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
    let mut m = Manifest { version: String::new(), assets: Vec::new() };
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
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).timeout(Duration::from_secs(600)).user_agent("tutti-update").build()
}

fn fetch_manifest() -> Option<Manifest> {
    let url = match base() {
        Some(b) => format!("{}/tutti-update.txt", b.trim_end_matches('/')),
        None => format!("{RELEASES}/latest/download/tutti-update.txt"),
    };
    let mut text = String::new();
    agent().get(&url).call().ok()?.into_reader().take(64 << 10).read_to_string(&mut text).ok()?;
    parse(&text, PUBLIC_KEY).filter(|m| newer(&m.version, env!("CARGO_PKG_VERSION")))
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
    *STATE.lock().unwrap() = Some(State { exe: exe.clone(), ..State::default() });
    if base().as_deref() == Some("off") {
        return;
    }
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(3));
        if let Some(m) = fetch_manifest() {
            let (mode, link) = match plan(&m, &exe) {
                Plan::Manual(link) => ("manual", link),
                _ => ("auto", String::new()),
            };
            if let Some(st) = STATE.lock().unwrap().as_mut() {
                if st.phase != "busy" && st.phase != "done" {
                    println!("update: version {} is out ({mode})", m.version);
                    (st.manifest, st.mode, st.link) = (Some(m), mode, link);
                }
            }
        }
        std::thread::sleep(CHECK_EVERY);
    });
}

/// (the version that is out, mode, phase, link): what the pages show.
pub fn status() -> (Option<String>, &'static str, &'static str, String) {
    match STATE.lock().unwrap().as_ref() {
        Some(st) => (st.manifest.as_ref().map(|m| m.version.clone()), st.mode, st.phase, st.link.clone()),
        None => (None, "", "", String::new()),
    }
}

pub fn status_json() -> String {
    let (latest, mode, phase, link) = status();
    let quote = |s: &str| format!("\"{}\"", s.replace(['"', '\\'], ""));
    format!("{{\"latest\":{},\"mode\":\"{mode}\",\"phase\":\"{phase}\",\"link\":{}}}", latest.map(|v| quote(&v)).unwrap_or("null".into()), quote(&link))
}

fn download(asset: &Asset, version: &str, to: &Path) -> Result<(), String> {
    if asset.size > MAX_FILE {
        return Err("file too large".into());
    }
    let answer = agent().get(&address(version, &asset.file)).call().map_err(|e| e.to_string())?;
    let mut bytes = Vec::with_capacity(asset.size as usize);
    answer.into_reader().take(asset.size + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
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
    st.manifest = Some(m);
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
        let body = "tutti=1\nversion=1.2.3\nasset=win:tutti.exe\ttutti.exe\tabcd\t12\nasset=x\t../evil\tab\t1\n";
        let text = sign(body, &private).unwrap();
        let m = parse(&text, &public).unwrap();
        assert_eq!((m.version.as_str(), m.assets.len(), m.assets[0].size), ("1.2.3", 1, 12));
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
