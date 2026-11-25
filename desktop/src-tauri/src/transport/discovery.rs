use mdns_sd::{ServiceDaemon, ServiceInfo};
use qrcode::render::svg;
use qrcode::QrCode;
use std::net::{IpAddr, Ipv4Addr};
use tracing::info;

const VIRTUAL_ADAPTER_KEYWORDS: &[&str] = &[
    "vethernet",
    "wsl",
    "hyper-v",
    "docker",
    "vmware",
    "virtualbox",
    "vbox",
    "tailscale",
    "zerotier",
    "loopback",
];

fn is_virtual_adapter(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    VIRTUAL_ADAPTER_KEYWORDS
        .iter()
        .any(|kw| lower.contains(kw))
}

fn subnet_rank(ip: Ipv4Addr) -> u8 {
    let octets = ip.octets();
    if octets[0] == 192 && octets[1] == 168 {
        0
    } else if octets[0] == 10 {
        1
    } else if octets[0] == 172 && (16..=31).contains(&octets[1]) {
        2
    } else {
        3
    }
}

pub fn sort_and_dedup_ipv4s(entries: Vec<(String, Ipv4Addr)>) -> Vec<String> {
    let mut filtered: Vec<(u8, u8, String)> = entries
        .into_iter()
        .filter(|(_, ip)| !ip.is_loopback() && !ip.is_link_local())
        .map(|(iface_name, ip)| {
            let virtual_rank = if is_virtual_adapter(&iface_name) {
                1
            } else {
                0
            };
            let net_rank = subnet_rank(ip);
            (virtual_rank, net_rank, ip.to_string())
        })
        .collect();

    filtered.sort_by(|a, b| (a.0, a.1, &a.2).cmp(&(b.0, b.1, &b.2)));

    let mut result = Vec::with_capacity(filtered.len());
    for (_, _, ip_str) in filtered {
        if !result.contains(&ip_str) {
            result.push(ip_str);
        }
    }
    result
}

pub fn collect_sorted_lan_ipv4s() -> Vec<String> {
    let Ok(list) = local_ip_address::list_afinet_netifas() else {
        return Vec::new();
    };
    let v4_entries = list
        .into_iter()
        .filter_map(|(name, ip)| match ip {
            IpAddr::V4(v4) => Some((name, v4)),
            IpAddr::V6(_) => None,
        })
        .collect();
    sort_and_dedup_ipv4s(v4_entries)
}

pub fn build_connect_uri(host: &str, port: u16) -> String {
    format!("lyricshover://connect?host={}&port={}", host.trim(), port)
}

pub fn render_qr_svg(payload: &str) -> Result<String, String> {
    let code = QrCode::new(payload.as_bytes())
        .map_err(|e| format!("failed to encode QR payload: {e}"))?;
    let svg_xml = code
        .render::<svg::Color>()
        .dark_color(svg::Color("#0F172A"))
        .light_color(svg::Color("#FFFFFF"))
        .min_dimensions(180, 180)
        .quiet_zone(true)
        .build();
    Ok(svg_xml)
}

fn sanitize_host_label(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('-');
    if trimmed.is_empty() {
        "LyricsHover-PC".to_string()
    } else {
        trimmed.to_string()
    }
}

pub struct MdnsAdvertiser {
    daemon: ServiceDaemon,
    fullname: String,
}

impl MdnsAdvertiser {
    pub fn start(port: u16) -> Result<(Self, String), String> {
        let daemon = ServiceDaemon::new()
            .map_err(|e| format!("failed to start mDNS daemon: {e}"))?;

        let raw_host = std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .unwrap_or_else(|_| "LyricsHover-PC".to_string());
        let display_name = if raw_host.trim().is_empty() {
            "LyricsHover-PC".to_string()
        } else {
            raw_host.trim().to_string()
        };
        let host_label = sanitize_host_label(&display_name);

        let service_type = "_lyricshover._tcp.local.";
        let instance_name = format!("LyricsHover-{host_label}");
        let host_name = format!("{host_label}.local.");
        let properties = [("path", "/ws"), ("ver", "1"), ("name", display_name.as_str())];

        let primary_ip = collect_sorted_lan_ipv4s()
            .into_iter()
            .next()
            .unwrap_or_default();

        let service_info = ServiceInfo::new(
            service_type,
            &instance_name,
            &host_name,
            primary_ip.as_str(),
            port,
            &properties[..],
        )
        .map_err(|e| format!("failed to build mDNS ServiceInfo: {e}"))?
        .enable_addr_auto();

        let fullname = service_info.get_fullname().to_string();
        daemon
            .register(service_info)
            .map_err(|e| format!("failed to register mDNS service: {e}"))?;

        info!("mDNS advertising '{fullname}' on port {port} (primary ip='{primary_ip}')");

        Ok((Self { daemon, fullname }, instance_name))
    }
}

impl Drop for MdnsAdvertiser {
    fn drop(&mut self) {
        let _ = self.daemon.unregister(&self.fullname);
        let _ = self.daemon.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prioritizes_physical_lan_over_virtual_adapters() {
        let sorted = sort_and_dedup_ipv4s(vec![
            ("vEthernet (WSL)".to_string(), Ipv4Addr::new(172, 24, 16, 1)),
            ("Loopback".to_string(), Ipv4Addr::new(127, 0, 0, 1)),
            ("LinkLocal".to_string(), Ipv4Addr::new(169, 254, 10, 2)),
            ("WLAN".to_string(), Ipv4Addr::new(192, 168, 1, 88)),
            ("Ethernet".to_string(), Ipv4Addr::new(10, 0, 0, 5)),
        ]);
        assert_eq!(
            sorted,
            vec!["192.168.1.88", "10.0.0.5", "172.24.16.1"]
        );
    }

    #[test]
    fn builds_connect_uri_and_renders_qr_svg() {
        let uri = build_connect_uri("192.168.1.50", 27149);
        assert_eq!(uri, "lyricshover://connect?host=192.168.1.50&port=27149");

        let svg = render_qr_svg(&uri).expect("QR SVG should render");
        assert!(svg.contains("<svg"));
        assert!(svg.contains("</svg>"));
    }
}
