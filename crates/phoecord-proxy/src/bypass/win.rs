//! What the bypass asks Windows: the running programs, the flow service, the router in use. Only
//! questions, and one start of PhoeCord's own service; nothing here needs an administrator.

use std::io;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_SERVICE_ALREADY_RUNNING, HANDLE, INVALID_HANDLE_VALUE, NO_ERROR,
};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetBestRoute2, GetIpNetEntry2, MIB_IPFORWARD_ROW2, MIB_IPNET_ROW2, ResolveIpNetEntry2,
};
use windows_sys::Win32::Networking::WinSock::{
    AF_INET, AF_INET6, IPPROTO_TCP, SOCKADDR_INET, SOCKET, TCP_TIMESTAMPS, setsockopt,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows_sys::Win32::System::Services::{
    CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatusEx, SC_HANDLE,
    SC_MANAGER_CONNECT, SC_STATUS_PROCESS_INFO, SERVICE_QUERY_STATUS, SERVICE_START,
    SERVICE_STATUS_PROCESS, StartServiceW,
};

/// A running program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Process {
    pub parent: u32,
    /// The file's name, in lower case.
    pub name: String,
}

pub fn processes() -> io::Result<Vec<Process>> {
    struct Snapshot(HANDLE);
    impl Drop for Snapshot {
        fn drop(&mut self) {
            // SAFETY: the handle is the snapshot's, closed once.
            unsafe { CloseHandle(self.0) };
        }
    }
    // SAFETY: no pointers; the handle is checked and closed by `Snapshot`.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let snapshot = Snapshot(snapshot);
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut out = Vec::new();
    // SAFETY: `entry` is writable and says its own size.
    let mut more = unsafe { Process32FirstW(snapshot.0, &mut entry) } != 0;
    while more {
        let name = &entry.szExeFile;
        let len = name.iter().position(|c| *c == 0).unwrap_or(name.len());
        out.push(Process {
            parent: entry.th32ParentProcessID,
            name: String::from_utf16_lossy(&name[..len]).to_lowercase(),
        });
        // SAFETY: as above.
        more = unsafe { Process32NextW(snapshot.0, &mut entry) } != 0;
    }
    Ok(out)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// A service of this computer, open for questions.
struct Service {
    handle: SC_HANDLE,
}

impl Drop for Service {
    fn drop(&mut self) {
        // SAFETY: opened by `Service::open`, closed once.
        unsafe { CloseServiceHandle(self.handle) };
    }
}

impl Service {
    fn open(name: &str, access: u32) -> io::Result<Service> {
        // SAFETY: null names mean this computer and its active database; `name` ends with a zero.
        unsafe {
            let manager = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT);
            if manager.is_null() {
                return Err(io::Error::last_os_error());
            }
            let handle = OpenServiceW(manager, wide(name).as_ptr(), access);
            let error = io::Error::last_os_error();
            CloseServiceHandle(manager);
            if handle.is_null() {
                return Err(error);
            }
            Ok(Service { handle })
        }
    }

    /// Its process, 0 while it does not run.
    fn process(&self) -> io::Result<u32> {
        let mut status = SERVICE_STATUS_PROCESS::default();
        let mut needed = 0;
        // SAFETY: the buffer is `status` and its size is given.
        let ok = unsafe {
            QueryServiceStatusEx(
                self.handle,
                SC_STATUS_PROCESS_INFO,
                (&raw mut status).cast(),
                size_of::<SERVICE_STATUS_PROCESS>() as u32,
                &mut needed,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(status.dwProcessId)
    }
}

/// The account the service `name` runs as. From the registry: the flow service lets users ask
/// whether it runs, not how it is set up.
fn service_account(name: &str) -> io::Result<String> {
    let mut text = [0u16; 128];
    let mut bytes = size_of_val(&text) as u32;
    // SAFETY: zero-terminated names; the buffer is writable, its size is given in bytes, and the
    // answer is a zero-terminated string within it.
    let error = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            wide(&format!(r"SYSTEM\CurrentControlSet\Services\{name}")).as_ptr(),
            wide("ObjectName").as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            text.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if error != NO_ERROR {
        return Err(io::Error::from_raw_os_error(error as i32));
    }
    let len = text.iter().position(|c| *c == 0).unwrap_or(text.len());
    Ok(String::from_utf16_lossy(&text[..len]))
}

/// The process of the service `name`, 0 while it does not run.
pub fn service_process(name: &str) -> io::Result<u32> {
    Service::open(name, SERVICE_QUERY_STATUS)?.process()
}

/// Starts the service `name`; it may run already.
pub fn start_service(name: &str) -> io::Result<()> {
    let service = Service::open(name, SERVICE_START)?;
    // SAFETY: an open handle and no arguments.
    if unsafe { StartServiceW(service.handle, 0, std::ptr::null()) } != 0 {
        return Ok(());
    }
    match io::Error::last_os_error() {
        e if e.raw_os_error() == Some(ERROR_SERVICE_ALREADY_RUNNING as i32) => Ok(()),
        e => Err(e),
    }
}

/// Whether the process at the other end of `pipe` is the service `name`, running as SYSTEM. Any
/// program may make a pipe of that name; only an administrator can register a service, so the
/// service manager's word on its process settles it.
pub fn is_the_service(
    pipe: &impl std::os::windows::io::AsRawHandle,
    name: &str,
) -> io::Result<bool> {
    let mut server = 0;
    // SAFETY: an open pipe's handle and a writable number.
    if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut server) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(server != 0
        && service_process(name)? == server
        && service_account(name)?.eq_ignore_ascii_case("LocalSystem"))
}

/// Asks for TCP timestamps on `socket`, which is not connected yet.
pub fn stamp(socket: &impl std::os::windows::io::AsRawSocket) -> io::Result<()> {
    let on = 1u32;
    // SAFETY: an open socket; the value is a number of the size given.
    let failed = unsafe {
        setsockopt(
            socket.as_raw_socket() as SOCKET,
            IPPROTO_TCP,
            TCP_TIMESTAMPS,
            (&raw const on).cast(),
            size_of::<u32>() as i32,
        )
    };
    if failed != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// What tells the network in use from others: its router's hardware address, or the adapter and
/// the next hop where there is none (a VPN). `None` without a way to the internet. Nothing is
/// sent, except the question for a router's address that Windows does not know yet.
pub fn network_traits() -> Option<Vec<u8>> {
    let mut to4 = SOCKADDR_INET::default();
    to4.Ipv4.sin_family = AF_INET;
    to4.Ipv4.sin_addr.S_un.S_addr = u32::from_ne_bytes([1, 1, 1, 1]);
    let mut to6 = SOCKADDR_INET::default();
    to6.Ipv6.sin6_family = AF_INET6;
    to6.Ipv6.sin6_addr.u.Byte = "2606:4700:4700::1111"
        .parse::<std::net::Ipv6Addr>()
        .ok()?
        .octets();
    [to4, to6].iter().find_map(|to| {
        let mut route = MIB_IPFORWARD_ROW2::default();
        let mut source = SOCKADDR_INET::default();
        // SAFETY: the addresses are initialised, the results writable; null and 0 leave the
        // choice of the adapter to Windows.
        let found = unsafe {
            GetBestRoute2(
                std::ptr::null(),
                0,
                std::ptr::null(),
                to,
                0,
                &mut route,
                &mut source,
            )
        };
        if found != NO_ERROR {
            return None;
        }
        let mut router = MIB_IPNET_ROW2 {
            Address: route.NextHop,
            InterfaceIndex: route.InterfaceIndex,
            InterfaceLuid: route.InterfaceLuid,
            ..Default::default()
        };
        // SAFETY: `router` names the neighbour and takes the answer.
        let hardware = unsafe {
            (GetIpNetEntry2(&mut router) == NO_ERROR && router.PhysicalAddressLength > 0)
                || (ResolveIpNetEntry2(&mut router, std::ptr::null()) == NO_ERROR
                    && router.PhysicalAddressLength > 0)
        };
        if hardware {
            let len = (router.PhysicalAddressLength as usize).min(router.PhysicalAddress.len());
            let address = &router.PhysicalAddress[..len];
            if address.iter().any(|b| *b != 0) {
                return Some(address.to_vec());
            }
        }
        // SAFETY: every byte of both unions was written by Windows or is zero.
        let (luid, hop) = unsafe {
            let hop = if route.NextHop.si_family == AF_INET {
                route
                    .NextHop
                    .Ipv4
                    .sin_addr
                    .S_un
                    .S_addr
                    .to_ne_bytes()
                    .to_vec()
            } else {
                route.NextHop.Ipv6.sin6_addr.u.Byte.to_vec()
            };
            (route.InterfaceLuid.Value.to_ne_bytes(), hop)
        };
        Some([&luid[..], &hop].concat())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sees_this_process() {
        let me = std::env::current_exe().unwrap();
        let name = me.file_name().unwrap().to_string_lossy().to_lowercase();
        assert!(processes().unwrap().iter().any(|p| p.name == name));
    }

    #[test]
    fn asks_about_services() {
        // Every Windows has these two; the second runs as another account.
        assert_ne!(service_process("EventLog").unwrap(), 0);
        let system = |name| {
            let account = service_account(name).unwrap();
            account.eq_ignore_ascii_case("LocalSystem")
        };
        assert!(system("Schedule"));
        assert!(!system("EventLog"));
        assert!(service_account("PhoeCordNoSuchService").is_err());
        assert!(service_process("PhoeCordNoSuchService").is_err());
    }

    #[test]
    fn a_pipe_of_our_own_is_not_the_service() {
        use tokio::net::windows::named_pipe::{ClientOptions, ServerOptions};
        let name = format!(r"\\.\pipe\phoecord-bypass-test-{}", std::process::id());
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let _server = ServerOptions::new().create(&name).unwrap();
            let client = ClientOptions::new().open(&name).unwrap();
            assert!(!is_the_service(&client, "Schedule").unwrap());
            assert!(is_the_service(&client, "PhoeCordNoSuchService").is_err());
        });
    }

    #[tokio::test]
    async fn stamps_a_socket_without_rights() {
        stamp(&tokio::net::TcpSocket::new_v4().unwrap()).unwrap();
        stamp(&tokio::net::TcpSocket::new_v6().unwrap()).unwrap();
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let to = l.local_addr().unwrap();
        super::super::conn::connect_stamped(to).await.unwrap();
    }

    #[test]
    fn the_network_stays_the_same() {
        assert_eq!(network_traits(), network_traits());
    }
}
