//! Knocking at the door of a protected room: no secret in hand, the newcomer
//! asks the relay to pass a request to the members; the room's creator answers
//! with the secret, sealed for this device alone (see `crypto`).

use crate::crypto::{self, Exchange};
use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tutti_proto as proto;

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// Waiting for the creator; the code is what to read out if asked.
    Waiting { code: String },
    /// Let in: the room's secret, in its invitation form.
    Admitted { key: String },
    Denied,
    Failed(String),
}

pub struct Knocker {
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
}

impl Knocker {
    /// `door` is the room's name on the wire, as written in the invitation.
    pub fn start(server: &str, door: &str, name: &str) -> Result<Knocker, String> {
        let server = crate::engine::resolve(server.trim())?;
        if !door.starts_with(proto::PROTECTED) {
            return Err("Invitation illisible : ce salon n'est pas protégé.".into());
        }
        let sock = UdpSocket::bind("0.0.0.0:0").map_err(|e| format!("Réseau : {e}"))?;
        sock.set_read_timeout(Some(Duration::from_millis(100))).ok();
        let mine = Exchange::new();
        let state = Arc::new(Mutex::new(State::Waiting { code: crypto::knock_code(&mine.public) }));
        let stop = Arc::new(AtomicBool::new(false));
        let (shared, halt, door, name) = (state.clone(), stop.clone(), door.to_string(), name.to_string());
        std::thread::Builder::new()
            .name("tutti-knock".into())
            .spawn(move || {
                let hello = proto::hello(proto::FLAG_KNOCK, &door, &name, 0, proto::INSTRUMENT_OTHER, None);
                let started = Instant::now();
                let mut token = 0u32;
                let mut last = Instant::now() - Duration::from_secs(5);
                let mut buf = [0u8; 512];
                let finish = |s: State, token: u32| {
                    *shared.lock().unwrap() = s;
                    if token != 0 {
                        let mut bye = vec![proto::MAGIC, proto::BYE];
                        bye.extend_from_slice(&token.to_le_bytes());
                        let _ = sock.send_to(&bye, server);
                    }
                };
                while !halt.load(Relaxed) {
                    if started.elapsed() > Duration::from_secs(180) {
                        return finish(State::Failed("Le créateur du salon n'a pas répondu.".into()), token);
                    }
                    if token == 0 && started.elapsed() > Duration::from_secs(6) {
                        return finish(State::Failed("Personne dans ce salon pour vous ouvrir.".into()), 0);
                    }
                    if last.elapsed() >= Duration::from_millis(if token == 0 { 400 } else { 1000 }) {
                        last = Instant::now();
                        if token == 0 {
                            let _ = sock.send_to(&hello, server);
                        } else {
                            let mut p = vec![proto::MAGIC, proto::SIGNAL];
                            p.extend_from_slice(&token.to_le_bytes());
                            p.push(0);
                            p.push(crypto::SIG_KNOCK);
                            p.extend_from_slice(&mine.public);
                            let _ = sock.send_to(&p, server);
                        }
                    }
                    let Ok((len, from)) = sock.recv_from(&mut buf) else { continue };
                    if from != server || len < 3 || buf[0] != proto::MAGIC {
                        continue;
                    }
                    let p = &buf[..len];
                    match p[1] {
                        proto::WELCOME if len >= 7 => token = proto::u32_at(p, 3).unwrap_or(0),
                        proto::SIGNALED if len > 3 => match p[3] {
                            crypto::SIG_ADMIT => {
                                if let Some(room) = crypto::admitted(&mine, &p[3..], &door) {
                                    return finish(State::Admitted { key: room.text() }, token);
                                }
                            }
                            crypto::SIG_DENY => return finish(State::Denied, token),
                            _ => {}
                        },
                        _ => {}
                    }
                }
                finish(State::Failed(String::new()), token);
            })
            .map_err(|e| e.to_string())?;
        Ok(Knocker { state, stop })
    }

    pub fn state(&self) -> State {
        self.state.lock().unwrap().clone()
    }
}

impl Drop for Knocker {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}
