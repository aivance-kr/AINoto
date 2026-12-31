//! 같은 공유기의 다른 기기가 접속할 이 PC 의 주소.

use std::net::Ipv4Addr;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Address {
    pub ip: Ipv4Addr,
    /// 어댑터 이름(예: Wi-Fi)
    pub name: String,
    /// VPN·가상 머신 어댑터로 보인다
    pub is_virtual: bool,
    #[serde(skip)]
    has_gateway: bool,
}

/// 이름이나 설명에 있으면 다른 기기가 닿을 수 없는 어댑터로 본다
const VIRTUAL: &[&str] = &[
    "virtual",
    "vethernet",
    "hyper-v",
    "wsl",
    "docker",
    "vmware",
    "vpn",
    "wireguard",
    "wintun",
    "tailscale",
    "zerotier",
    "hamachi",
    "tap-",
    "tunnel",
    "loopback",
];

impl Address {
    pub fn new(ip: Ipv4Addr, name: &str, description: &str, has_gateway: bool) -> Self {
        let text = format!("{name} {description}").to_lowercase();
        Self {
            ip,
            name: name.into(),
            is_virtual: VIRTUAL.iter().any(|word| text.contains(word)),
            has_gateway,
        }
    }
}

/// 사설 주소만 남기고, 폰에서 접속될 만한 순서로 늘어놓는다.
pub fn rank(mut found: Vec<Address>) -> Vec<Address> {
    found.retain(|a| a.ip.is_private());
    found.sort_by_key(|a| (a.is_virtual, !a.has_gateway));
    found
}

#[cfg(windows)]
pub fn addresses() -> Vec<Address> {
    use ipconfig::{IfType, OperStatus};
    let mut found = Vec::new();
    for adapter in ipconfig::get_adapters().unwrap_or_default() {
        if adapter.oper_status() != OperStatus::IfOperStatusUp {
            continue;
        }
        let has_gateway = adapter.gateways().iter().any(|ip| ip.is_ipv4());
        for ip in adapter.ip_addresses() {
            if let std::net::IpAddr::V4(ip) = ip {
                let (name, about) = (adapter.friendly_name(), adapter.description());
                let mut address = Address::new(*ip, name, about, has_gateway);
                address.is_virtual |= matches!(adapter.if_type(), IfType::Ppp | IfType::Tunnel);
                found.push(address);
            }
        }
    }
    rank(found)
}

/// 개발용. 기본 경로의 주소 하나만 찾는다. UDP 는 연결만으로는 아무것도 보내지 않는다.
#[cfg(not(windows))]
pub fn addresses() -> Vec<Address> {
    let find = || {
        let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
        socket.connect("192.0.2.1:9").ok()?;
        match socket.local_addr().ok()?.ip() {
            std::net::IpAddr::V4(ip) => Some(Address::new(ip, "", "", true)),
            _ => None,
        }
    };
    rank(find().into_iter().collect())
}

/// `<PC 이름>.local`. 기기에 따라 열리지 않을 수 있어 보조로만 쓴다.
pub fn pc_host() -> Option<String> {
    local_host(&computer_name()?)
}

fn local_host(name: &str) -> Option<String> {
    let valid = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    valid.then(|| format!("{}.local", name.to_lowercase()))
}

/// `COMPUTERNAME` 환경변수는 15자에서 잘리므로 쓰지 않는다.
#[cfg(windows)]
fn computer_name() -> Option<String> {
    use windows_sys::Win32::System::SystemInformation::{
        ComputerNameDnsHostname, GetComputerNameExW,
    };
    let mut name = [0u16; 256];
    let mut len = name.len() as u32;
    // SAFETY: 버퍼와 그 길이를 함께 넘긴다
    let ok = unsafe { GetComputerNameExW(ComputerNameDnsHostname, name.as_mut_ptr(), &mut len) };
    (ok != 0).then(|| String::from_utf16_lossy(&name[..len as usize]))
}

#[cfg(not(windows))]
fn computer_name() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reachable_addresses_come_first() {
        let address = |ip: &str, name, about, gateway| {
            Address::new(ip.parse().unwrap(), name, about, gateway)
        };
        let ranked = rank(vec![
            address(
                "172.28.0.1",
                "vEthernet (WSL)",
                "Hyper-V Virtual Ethernet Adapter",
                false,
            ),
            address("10.8.0.2", "회사", "WireGuard Tunnel", true),
            address(
                "192.168.56.1",
                "이더넷 3",
                "VirtualBox Host-Only Ethernet Adapter",
                false,
            ),
            address("192.168.9.4", "이더넷 2", "Realtek PCIe GbE", false),
            address("169.254.3.4", "이더넷", "Realtek PCIe GbE", false),
            address("203.0.113.7", "이더넷", "Realtek PCIe GbE", true),
            address("127.0.0.1", "Loopback", "", false),
            address("192.168.0.12", "Wi-Fi", "Intel(R) Wi-Fi 6 AX201", true),
        ]);
        let ips: Vec<_> = ranked.iter().map(|a| a.ip.to_string()).collect();
        assert_eq!(ips[..2], ["192.168.0.12", "192.168.9.4"]);
        assert_eq!(ips.len(), 5, "{ips:?}");
        assert!(ranked[2..].iter().all(|a| a.is_virtual), "{ranked:?}");
        assert!(!ranked[1].is_virtual);
    }

    #[test]
    fn this_pc_lists_only_private_addresses() {
        assert!(addresses().iter().all(|a| a.ip.is_private()));
        #[cfg(windows)]
        assert!(!computer_name().unwrap().is_empty());
    }

    #[test]
    fn pc_name_must_work_in_a_url() {
        assert_eq!(
            local_host("DESKTOP-AB12").as_deref(),
            Some("desktop-ab12.local")
        );
        assert_eq!(local_host("거실PC"), None);
        assert_eq!(local_host(""), None);
    }
}
