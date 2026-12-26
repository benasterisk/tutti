//! Asks the network to treat our audio as voice traffic.
//!
//! The packets are marked with a DSCP class. Home routers and, above all,
//! Wi-Fi access points (WMM) use it to send audio before everything else;
//! most Internet providers ignore or erase it, so the gain is on the local leg.

use std::net::{SocketAddr, UdpSocket};

/// Linux, Android, macOS: the TOS byte of the socket.
#[cfg(not(windows))]
pub(crate) fn mark_voice(sock: &UdpSocket, _dest: SocketAddr) {
    let _ = socket2::SockRef::from(sock).set_tos(tutti_proto::TOS_VOICE);
}

/// Windows ignores the TOS byte set by an application; the QoS service (qWAVE)
/// has to be asked to mark the flow.
#[cfg(windows)]
pub(crate) fn mark_voice(sock: &UdpSocket, dest: SocketAddr) {
    use std::os::windows::io::AsRawSocket;
    use std::sync::OnceLock;
    use windows_sys::Win32::NetworkManagement::QoS::{
        QOSAddSocketToFlow, QOSCreateHandle, QOSTrafficTypeVoice, QOS_NON_ADAPTIVE_FLOW, QOS_VERSION,
    };
    static HANDLE: OnceLock<isize> = OnceLock::new();
    let handle = *HANDLE.get_or_init(|| {
        let version = QOS_VERSION { MajorVersion: 1, MinorVersion: 0 };
        let mut h = std::ptr::null_mut();
        if unsafe { QOSCreateHandle(&version, &mut h) } == 0 {
            0
        } else {
            h as isize
        }
    });
    if handle == 0 {
        return;
    }
    let addr = socket2::SockAddr::from(dest);
    let mut flow = 0u32;
    unsafe {
        QOSAddSocketToFlow(
            handle as _,
            sock.as_raw_socket() as _,
            addr.as_ptr() as *const _,
            QOSTrafficTypeVoice,
            QOS_NON_ADAPTIVE_FLOW,
            &mut flow,
        );
    }
}
