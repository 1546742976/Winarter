//! The Windows IP Helper tables give us the owners of local endpoints.
//! Keep addresses inside the scanner, never in the UI or saved policy.
use std::net::{IpAddr, SocketAddr};
use windows_sys::Win32::{
    NetworkManagement::IpHelper::*,
    Networking::WinSock::{AF_INET, AF_INET6},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Tcp {
    pub pid: u32,
    pub local: SocketAddr,
    // Listening sockets have no remote endpoint.
    pub peer: Option<SocketAddr>,
}

#[derive(Default)]
pub(crate) struct Snapshot {
    pub tcp: Vec<Tcp>,
    pub udp: Vec<(u32, SocketAddr)>,
}
fn endpoint(ip: IpAddr, port: u32) -> SocketAddr {
    SocketAddr::new(ip.to_canonical(), u16::from_be(port as u16))
}
fn v4(addr: u32) -> IpAddr {
    IpAddr::from(addr.to_ne_bytes())
}

// Rows contain only integer fields and are aligned to DWORD. Do not trust a
// stale size if the network changes between the size and data queries.
fn table(af: u16, udp: bool) -> Vec<u32> {
    let mut buf = Vec::<u32>::new();
    let mut size = 0u32;
    for _ in 0..3 {
        let ptr = if buf.is_empty() {
            std::ptr::null_mut()
        } else {
            buf.as_mut_ptr().cast()
        };
        // SAFETY: Either a null query, or a buffer of at least size bytes.
        let ret = unsafe {
            if udp {
                GetExtendedUdpTable(ptr, &mut size, 0, af.into(), UDP_TABLE_OWNER_PID, 0)
            } else {
                GetExtendedTcpTable(ptr, &mut size, 0, af.into(), TCP_TABLE_OWNER_PID_ALL, 0)
            }
        };
        if ret == 0 {
            return buf;
        }
        if ret != windows_sys::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER
            || !(4..32_000_000).contains(&size)
        {
            break;
        }
        buf.resize(size.div_ceil(4) as usize + 512, 0);
        size = (buf.len() * 4) as u32;
    }
    Vec::new()
}
impl Snapshot {
    pub fn read(include_udp: bool) -> Self {
        let mut snap = Self::default();
        for af in [AF_INET, AF_INET6] {
            macro_rules! rows {
                ($udp:expr,$ty:ty,$r:ident,$body:block) => {
                    let buf = table(af, $udp);
                    if let Some((count, data)) = buf.split_first() {
                        let words = std::mem::size_of::<$ty>() / 4;
                        for chunk in data.chunks_exact(words).take(*count as usize) {
                            // SAFETY: Windows MIB owner-PID records are DWORD-sized
                            // multiples with no invalid integer representations.
                            let $r =
                                unsafe { std::ptr::read_unaligned(chunk.as_ptr().cast::<$ty>()) };
                            $body
                        }
                    }
                };
            }
            let mut add = |pid, state, local, remote| {
                if matches!(state, 2u32 | 5u32) {
                    snap.tcp.push(Tcp {
                        pid,
                        local,
                        peer: (state == 5).then_some(remote),
                    });
                }
            };
            if af == AF_INET {
                rows!(false, MIB_TCPROW_OWNER_PID, r, {
                    add(
                        r.dwOwningPid,
                        r.dwState,
                        endpoint(v4(r.dwLocalAddr), r.dwLocalPort),
                        endpoint(v4(r.dwRemoteAddr), r.dwRemotePort),
                    );
                });
                if include_udp {
                    rows!(true, MIB_UDPROW_OWNER_PID, r, {
                        snap.udp
                            .push((r.dwOwningPid, endpoint(v4(r.dwLocalAddr), r.dwLocalPort)));
                    });
                }
            } else {
                rows!(false, MIB_TCP6ROW_OWNER_PID, r, {
                    add(
                        r.dwOwningPid,
                        r.dwState,
                        endpoint(r.ucLocalAddr.into(), r.dwLocalPort),
                        endpoint(r.ucRemoteAddr.into(), r.dwRemotePort),
                    );
                });
                if include_udp {
                    rows!(true, MIB_UDP6ROW_OWNER_PID, r, {
                        snap.udp
                            .push((r.dwOwningPid, endpoint(r.ucLocalAddr.into(), r.dwLocalPort)));
                    });
                }
            }
        }
        snap
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn owns_local_game_ports_in_network_byte_order() {
        use std::net::{TcpListener, TcpStream, UdpSocket};
        let me = std::process::id();
        for ip in ["127.0.0.1", "::1"] {
            let Ok(server) = TcpListener::bind((ip, 0)) else {
                continue;
            };
            let relay = server.local_addr().unwrap();
            let game = TcpStream::connect(relay).unwrap();
            let client = game.local_addr().unwrap();
            let _accepted = server.accept().unwrap();
            let udp = UdpSocket::bind((ip, 0)).unwrap();
            let table = Snapshot::read(true);
            for (local, peer) in [(client, Some(relay)), (relay, Some(client)), (relay, None)] {
                assert!(table.tcp.contains(&Tcp {
                    pid: me,
                    local,
                    peer
                }));
            }
            assert!(table.udp.contains(&(me, udp.local_addr().unwrap())));
        }
    }
}
