//! Adapter discovery, and DNS switching.

use crate::exec::{self, ps_quote};
use crate::reg;

const CLASS: &str = r"SYSTEM\CurrentControlSet\Control\Class\{4d36e972-e325-11ce-bfc1-08002be10318}";
pub const TCP4: &str = r"SYSTEM\CurrentControlSet\Services\Tcpip\Parameters\Interfaces";
const TCP6: &str = r"SYSTEM\CurrentControlSet\Services\Tcpip6\Parameters\Interfaces";

pub struct Dns {
    pub name: &'static str,
    pub note: &'static str,
    pub v4: &'static [&'static str],
    pub v6: &'static [&'static str],
}

pub static DNS: &[Dns] = &[
    Dns { name: "Automatic (router / ISP)", note: "Removes manual DNS servers", v4: &[], v6: &[] },
    Dns { name: "Cloudflare", note: "1.1.1.1 - fast, no filtering", v4: &["1.1.1.1", "1.0.0.1"], v6: &["2606:4700:4700::1111", "2606:4700:4700::1001"] },
    Dns { name: "Google", note: "8.8.8.8 - no filtering", v4: &["8.8.8.8", "8.8.4.4"], v6: &["2001:4860:4860::8888", "2001:4860:4860::8844"] },
    Dns { name: "Quad9", note: "9.9.9.9 - blocks malware domains", v4: &["9.9.9.9", "149.112.112.112"], v6: &["2620:fe::fe", "2620:fe::9"] },
    Dns { name: "AdGuard", note: "94.140.14.14 - blocks ads and trackers", v4: &["94.140.14.14", "94.140.15.15"], v6: &["2a10:50c0::ad1:ff", "2a10:50c0::ad2:ff"] },
];

#[derive(Clone)]
pub struct Nic {
    pub key: String,
    pub guid: String,
    pub name: String,
    pub connected: bool,
}

impl Nic {
    pub fn property(&self, name: &str) -> Option<bool> {
        reg::lm_text(&self.key, name).map(|v| v != "0")
    }
}

/// Physical adapters only; virtual, VPN and Bluetooth adapters are left alone.
pub fn adapters() -> Vec<Nic> {
    const NCF_PHYSICAL: u32 = 0x4;
    reg::subkeys(CLASS)
        .into_iter()
        .filter(|k| k.len() == 4 && k.bytes().all(|b| b.is_ascii_digit()))
        .filter_map(|k| {
            let key = format!(r"{CLASS}\{k}");
            let id = reg::lm_text(&key, "ComponentId").unwrap_or_default().to_lowercase();
            if reg::dword(&key, "Characteristics")? & NCF_PHYSICAL == 0 || id.starts_with("bth") {
                return None;
            }
            let guid = reg::lm_text(&key, "NetCfgInstanceId")?;
            let ip = format!(r"{TCP4}\{guid}");
            let connected = ["DhcpIPAddress", "IPAddress"].iter().any(|v| {
                reg::lm_text(&ip, v).is_some_and(|a| !a.is_empty() && a != "0.0.0.0")
            });
            Some(Nic { name: reg::lm_text(&key, "DriverDesc")?, key, guid, connected })
        })
        .collect()
}

/// Manually configured servers (IPv4, IPv6); empty means automatic.
pub fn static_dns(guid: &str) -> (String, String) {
    let get = |base: &str| {
        reg::lm_text(&format!(r"{base}\{guid}"), "NameServer")
            .unwrap_or_default()
            .split([',', ' '])
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(",")
    };
    (get(TCP4), get(TCP6))
}

/// Set static servers; two empty lists switch the adapter back to automatic.
pub fn set_dns(guid: &str, v4: &str, v6: &str) -> Result<(), String> {
    let list: Vec<String> =
        v4.split(',').chain(v6.split(',')).filter(|s| !s.is_empty()).map(ps_quote).collect();
    let set = if list.is_empty() {
        String::new()
    } else {
        format!("Set-DnsClientServerAddress -InterfaceIndex $a.ifIndex -ServerAddresses @({});", list.join(","))
    };
    // Reset first, so an address family missing from the new list does not keep old servers.
    exec::powershell(&format!(
        "$a=Get-NetAdapter -IncludeHidden | Where-Object InterfaceGuid -eq {};\
         if(-not $a){{ throw 'network adapter not found' }};\
         Set-DnsClientServerAddress -InterfaceIndex $a.ifIndex -ResetServerAddresses;{set}\
         Clear-DnsClientCache",
        ps_quote(guid)
    ))
    .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn dns_presets_are_valid_addresses() {
        for d in DNS {
            assert!(d.v4.iter().all(|a| a.parse::<Ipv4Addr>().is_ok()), "{}", d.name);
            assert!(d.v6.iter().all(|a| a.parse::<std::net::Ipv6Addr>().is_ok()), "{}", d.name);
        }
    }
}
