//! Finding the computer's private IPv4 addresses. Kept behind a small trait so
//! tests use a stand-in and no crate beyond the lock file is needed.

use super::server::is_private_bind_address;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};

pub trait AddressFinder: Send + Sync {
    fn lan_ipv4(&self) -> Vec<Ipv4Addr>;
}

/// Default finder: asks the operating system which local address it would use
/// for an outbound route. This sends no packet; UDP connect only checks a route.
/// It returns at most one address. Listing every interface needs a platform API
/// or a crate such as if-addrs; see the report.
pub struct SystemAddressFinder;

fn is_home_address(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    is_private_bind_address(ip) && !(octets[0] == 100 && (64..=127).contains(&octets[1]))
}

impl AddressFinder for SystemAddressFinder {
    fn lan_ipv4(&self) -> Vec<Ipv4Addr> {
        let Ok(socket) = UdpSocket::bind("0.0.0.0:0") else {
            return Vec::new();
        };
        // RFC 5737 documentation address; connect performs no network traffic.
        if socket.connect("192.0.2.1:9").is_err() {
            return Vec::new();
        }
        match socket.local_addr() {
            Ok(SocketAddr::V4(address)) if is_home_address(*address.ip()) => {
                vec![*address.ip()]
            }
            _ => Vec::new(),
        }
    }
}

/// Picks the address to bind from what a finder reports: the first home
/// network address, never 0.0.0.0, a public address, or carrier/VPN 100.64/10.
pub fn choose_address(finder: &dyn AddressFinder) -> Option<Ipv4Addr> {
    finder
        .lan_ipv4()
        .into_iter()
        .find(|ip| is_home_address(*ip))
}
