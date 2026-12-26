//! How the musicians reach this relay from outside.
//!
//! A thread asks the home router, through UPnP, to open the relay's two UDP
//! ports towards this machine, and learns the public address on the way. When
//! the router does not answer, the public address is asked of a web service
//! instead, so the administration page can still tell what to give out and
//! how to open the ports by hand.
//!
//! TUTTI_UPNP=0 skips the router, TUTTI_PUBLIC_LOOKUP=0 the web service, and
//! TUTTI_PUBLIC_ADDR=name.example.org states the public address outright.

use crate::State;
use igd_next::{search_gateway, AddPortError, PortMappingProtocol, SearchOptions};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub enum Upnp {
    Off,
    Searching,
    /// Both ports are redirected to this machine.
    Open,
    /// No router answered: UPnP is switched off there, or filtered on the way.
    NoGateway,
    /// The router answered and said no; the text is its reason.
    Refused(String),
}

#[derive(Clone, Debug)]
pub struct Net {
    pub upnp: Upnp,
    /// This machine on the local network.
    pub local: Option<IpAddr>,
    pub gateway: Option<IpAddr>,
    /// The address seen from the Internet, and who told us: "upnp", "web" or "manual".
    pub external: Option<String>,
    pub source: &'static str,
    /// The router's own outside address is a private one: the provider shares one
    /// public address between customers, or there is a second router in front.
    /// Nothing opened here can then be reached from the Internet.
    pub shared: bool,
}

impl Net {
    pub fn new() -> Net {
        Net { upnp: Upnp::Searching, local: None, gateway: None, external: None, source: "", shared: false }
    }

    /// What clients are told (see `proto::INFO`): "public lan", "-" for what is unknown.
    pub fn info(&self, port: u16) -> String {
        let with_port = |host: &str| if port == tutti_proto::DEFAULT_PORT { host.to_string() } else { format!("{host}:{port}") };
        let public = self.external.as_deref().filter(|_| !self.shared || self.source != "upnp").map(with_port);
        let lan = self.local.map(|ip| with_port(&ip.to_string()));
        format!("{} {}", public.unwrap_or_else(|| "-".into()), lan.unwrap_or_else(|| "-".into()))
    }
}

/// The address this machine uses to go out: the one the others on the network reach it at.
/// (Connecting a UDP socket sends nothing; it only makes the system pick the route.)
pub fn local_ip() -> Option<IpAddr> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("192.0.2.1:9").ok()?;
    let ip = sock.local_addr().ok()?.ip();
    (!ip.is_unspecified() && !ip.is_loopback()).then_some(ip)
}

fn is_private(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_private() || v4.is_loopback() || v4.is_link_local() || (o[0] == 100 && (64..128).contains(&o[1])) || *v4 == Ipv4Addr::UNSPECIFIED
        }
        IpAddr::V6(_) => false,
    }
}

/// Asks a "what is my address" service, in plain HTTP: the answer is only shown to
/// the user, never trusted for anything else.
fn web_lookup() -> Option<IpAddr> {
    for host in ["api.ipify.org", "checkip.amazonaws.com"] {
        let Some(addr) = (host, 80).to_socket_addrs().ok().and_then(|mut a| a.find(|x| x.is_ipv4())) else { continue };
        let Ok(mut s) = TcpStream::connect_timeout(&addr, Duration::from_secs(4)) else { continue };
        let _ = s.set_read_timeout(Some(Duration::from_secs(4)));
        if write!(s, "GET / HTTP/1.0\r\nHost: {host}\r\nUser-Agent: tutti-relay\r\nConnection: close\r\n\r\n").is_err() {
            continue;
        }
        let mut answer = String::new();
        let _ = s.take(4096).read_to_string(&mut answer);
        if let Some(ip) = answer.rsplit("\r\n\r\n").next().and_then(|body| body.trim().parse::<Ipv4Addr>().ok()) {
            if !is_private(&IpAddr::V4(ip)) {
                return Some(IpAddr::V4(ip));
            }
        }
    }
    None
}

/// The UPnP error number in a router's refusal, when the library hands it over as raw text.
fn upnp_code(text: &str) -> Option<u16> {
    let at = text.find("<errorCode>")? + "<errorCode>".len();
    text[at..].split('<').next()?.trim().parse().ok()
}

fn enabled(var: &str) -> bool {
    std::env::var(var).map(|v| v != "0").unwrap_or(true)
}

/// One round: returns what was found.
fn probe(port: u16) -> Net {
    let mut net = Net::new();
    net.local = local_ip();
    net.upnp = Upnp::Off;
    let mut from_router: Option<IpAddr> = None;

    if let (true, Some(IpAddr::V4(local))) = (enabled("TUTTI_UPNP"), net.local) {
        // Search from the address that faces the network, not from a virtual adapter.
        let options = SearchOptions {
            bind_addr: SocketAddr::new(IpAddr::V4(local), 0),
            timeout: Some(Duration::from_secs(6)),
            single_search_timeout: Some(Duration::from_secs(3)),
            ..Default::default()
        };
        match search_gateway(options) {
            Err(_) => net.upnp = Upnp::NoGateway,
            Ok(gateway) => {
                net.gateway = Some(gateway.addr.ip());
                from_router = gateway.get_external_ip().ok();
                net.upnp = Upnp::Open;
                for p in [port, port + 1] {
                    let to = SocketAddr::new(IpAddr::V4(local), p);
                    let name = if p == port { "Tutti-audio" } else { "Tutti-video" };
                    // An hour, renewed while the relay runs; some routers only know "for ever".
                    let mut result = gateway.add_port(PortMappingProtocol::UDP, p, to, 3600, name);
                    // Some routers only know "for ever" (UPnP error 725), said in a way or another.
                    let permanent_only = match &result {
                        Err(AddPortError::OnlyPermanentLeasesSupported) => true,
                        Err(e) => upnp_code(&e.to_string()) == Some(725),
                        Ok(()) => false,
                    };
                    if permanent_only {
                        result = gateway.add_port(PortMappingProtocol::UDP, p, to, 0, name);
                    }
                    if let Err(e) = result {
                        // A short word the administration page turns into a sentence.
                        net.upnp = Upnp::Refused(match (&e, upnp_code(&e.to_string())) {
                            (AddPortError::PortInUse, _) | (_, Some(718)) => format!("in_use {p}"),
                            (AddPortError::ActionNotAuthorized, _) | (_, Some(606)) => "not_allowed".into(),
                            (_, Some(code)) => format!("code {code}"),
                            (other, None) => other.to_string().chars().take(120).collect(),
                        });
                        break;
                    }
                }
            }
        }
    }

    net.shared = from_router.map(|ip| is_private(&ip)).unwrap_or(false);
    if let Ok(manual) = std::env::var("TUTTI_PUBLIC_ADDR") {
        if !manual.trim().is_empty() {
            net.external = Some(manual.trim().to_string());
            net.source = "manual";
            return net;
        }
    }
    match from_router.filter(|ip| !is_private(ip)) {
        Some(ip) => {
            net.external = Some(ip.to_string());
            net.source = "upnp";
        }
        None if enabled("TUTTI_PUBLIC_LOOKUP") => {
            if let Some(ip) = web_lookup() {
                net.external = Some(ip.to_string());
                net.source = "web";
            }
        }
        None => {}
    }
    net
}

pub fn spawn(state: Arc<Mutex<State>>, port: u16) {
    std::thread::spawn(move || loop {
        let net = probe(port);
        let settled = net.upnp == Upnp::Open || net.upnp == Upnp::Off;
        match &net.upnp {
            Upnp::Open => println!("router: ports {port}-{} opened by UPnP; public address {}", port + 1, net.external.as_deref().unwrap_or("unknown")),
            Upnp::Off => println!("router: UPnP not used; public address {}", net.external.as_deref().unwrap_or("unknown")),
            Upnp::NoGateway => println!("router: no UPnP answer, the ports must be opened by hand; public address {}", net.external.as_deref().unwrap_or("unknown")),
            Upnp::Refused(why) => println!("router: refused to open the ports ({why})"),
            Upnp::Searching => {}
        }
        // Keep the last good answer's addresses if this round found less.
        {
            let mut st = state.lock().unwrap();
            let old = std::mem::replace(&mut st.net, net);
            if st.net.external.is_none() {
                st.net.external = old.external;
                st.net.source = old.source;
            }
        }
        // Renew well before the hour is over; look again sooner while it fails.
        std::thread::sleep(Duration::from_secs(if settled { 1200 } else { 120 }));
    });
}
