//! Which process on this computer a connection to the proxy comes from. Several clients can share
//! one proxy (a second `launch` reuses it), and SoundboardToVoice's sound must go to the one that
//! asked for it ([`crate::mic_relay`]).

use std::net::SocketAddr;

/// The process whose end of a loopback connection is `peer`; `None` when the system does not say
/// (not Windows, IPv6, the connection is gone).
#[cfg(windows)]
pub fn process_of(peer: SocketAddr) -> Option<u32> {
    use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_CONNECTIONS,
    };
    use windows_sys::Win32::Networking::WinSock::AF_INET;

    let SocketAddr::V4(peer) = peer else {
        return None;
    };
    // As the table holds them: the address's bytes, and the port's in network order.
    let address = u32::from_ne_bytes(peer.ip().octets());
    let port = u32::from(peer.port().to_be());
    let mut size = 0u32;
    let mut table: Vec<u32> = Vec::new();
    // The table may grow between asking for its size and reading it.
    for _ in 0..4 {
        // SAFETY: `table` holds at least `size` bytes, aligned for the table's 32-bit fields, or
        // is null while `size` is 0 and only the size is asked for.
        let answer = unsafe {
            let buffer = if table.is_empty() {
                std::ptr::null_mut()
            } else {
                table.as_mut_ptr().cast()
            };
            GetExtendedTcpTable(
                buffer,
                &mut size,
                0,
                u32::from(AF_INET),
                TCP_TABLE_OWNER_PID_CONNECTIONS,
                0,
            )
        };
        match answer {
            NO_ERROR if !table.is_empty() => break,
            NO_ERROR | ERROR_INSUFFICIENT_BUFFER => {
                table = vec![0; (size as usize).div_ceil(4)];
            }
            _ => return None,
        }
    }
    let rows = *table.first()? as usize;
    let row_words = size_of::<MIB_TCPROW_OWNER_PID>() / 4;
    table[1..]
        .chunks_exact(row_words)
        .take(rows)
        // state, local address, local port, remote address, remote port, process
        .find(|row| row[1] == address && row[2] & 0xFFFF == port)
        .map(|row| row[5])
}

#[cfg(not(windows))]
pub fn process_of(_peer: SocketAddr) -> Option<u32> {
    None
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};

    #[test]
    fn a_connections_own_end_names_its_process() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let _client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (_accepted, peer) = listener.accept().unwrap();
        assert_eq!(process_of(peer), Some(std::process::id()));
    }
}
