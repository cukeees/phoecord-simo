//! Which network this is: the traits [`super::memory::Memory::name_of`] hashes.

/// What tells this network from others; `None` without a way to the internet. May take a moment:
/// call it off the async threads.
#[cfg(windows)]
pub fn traits() -> Option<Vec<u8>> {
    super::win::network_traits()
}

/// The router's hardware address, from the kernel's tables.
#[cfg(target_os = "linux")]
pub fn traits() -> Option<Vec<u8>> {
    let routes = std::fs::read_to_string("/proc/net/route").ok()?;
    let neighbours = std::fs::read_to_string("/proc/net/arp").unwrap_or_default();
    linux(&routes, &neighbours)
}

#[cfg(any(target_os = "linux", test))]
fn linux(routes: &str, neighbours: &str) -> Option<Vec<u8>> {
    // Interface, destination, gateway (hex, in the machine's byte order), flags, …, metric.
    let (interface, gateway) = routes
        .lines()
        .skip(1)
        .filter_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            let all = f.get(1) == Some(&"00000000") && f.get(7) == Some(&"00000000");
            all.then(|| Some((f.get(6)?.parse::<u32>().ok()?, f[0], *f.get(2)?)))?
        })
        .min()
        .map(|(_, interface, gateway)| (interface, gateway))?;
    let address = u32::from_str_radix(gateway, 16).ok()?.to_ne_bytes();
    let address = std::net::Ipv4Addr::from(address).to_string();
    let hardware = neighbours.lines().skip(1).find_map(|line| {
        let f: Vec<&str> = line.split_whitespace().collect();
        (f.first() == Some(&address.as_str())).then(|| f.get(3).copied())?
    });
    Some(match hardware {
        Some(h) if h != "00:00:00:00:00:00" => h.as_bytes().to_vec(),
        _ => format!("{interface} {address}").into_bytes(),
    })
}

/// The router's hardware address, as macOS's own tools print it.
#[cfg(target_os = "macos")]
pub fn traits() -> Option<Vec<u8>> {
    let run = |program: &str, args: &[&str]| {
        let out = crate::process::command(program).args(args).output().ok()?;
        String::from_utf8(out.stdout).ok()
    };
    let route = run("/sbin/route", &["-n", "get", "default"])?;
    let field = |name: &str| {
        route
            .lines()
            .find_map(|l| l.trim().strip_prefix(name))
            .map(str::trim)
    };
    let interface = field("interface:")?;
    let Some(gateway) = field("gateway:") else {
        return Some(interface.as_bytes().to_vec());
    };
    let table = run("/usr/sbin/arp", &["-n", gateway]).unwrap_or_default();
    Some(match table.split_whitespace().nth(3) {
        Some(h) if h.contains(':') => h.as_bytes().to_vec(),
        _ => format!("{interface} {gateway}").into_bytes(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_endian = "little")]
    #[test]
    fn reads_linuxs_tables() {
        let routes = "Iface Destination Gateway Flags RefCnt Use Metric Mask MTU Window IRTT\n\
                      wlan0 00000000 0101A8C0 0003 0 0 600 00000000 0 0 0\n\
                      eth0 00000000 0100000A 0003 0 0 100 00000000 0 0 0\n\
                      eth0 0000000A 00000000 0001 0 0 100 00FFFFFF 0 0 0\n";
        let arp = "IP address HW type Flags HW address Mask Device\n\
                   10.0.0.1 0x1 0x2 aa:bb:cc:dd:ee:ff * eth0\n";
        assert_eq!(linux(routes, arp).unwrap(), b"aa:bb:cc:dd:ee:ff");
        assert_eq!(linux(routes, "").unwrap(), b"eth0 10.0.0.1");
        assert_eq!(linux("Iface\n", arp), None);
    }
}
