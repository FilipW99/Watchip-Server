//! Announcing the server on the local network with DNS-SD (Bonjour), so
//! apps can list it without anyone typing an address. The service type is
//! `_watchip._tcp`; its TXT record carries the server's id, name, version
//! and API version, the same as `GET /api/server` (see
//! `docs/connecting.md`).
//!
//! Multicast doesn't leave a Docker container on the default bridge
//! network, so apps also look for servers on port 8460 of their own network.

use std::net::{IpAddr, SocketAddr};

use mdns_sd::{IfKind, ServiceDaemon, ServiceInfo};

pub const SERVICE_TYPE: &str = "_watchip._tcp.local.";

/// DNS labels (the instance name) are at most 63 bytes.
const MAX_INSTANCE_NAME: usize = 63;
/// A TXT entry is at most 255 bytes, `name=` included.
const MAX_TXT_NAME: usize = 200;

/// The running announcement; it's withdrawn when stopped.
pub struct Announcer {
    daemon: ServiceDaemon,
    fullname: String,
}

impl Announcer {
    /// Starts answering DNS-SD queries for this server. Returns None when the
    /// server only listens on a loopback address, or multicast DNS can't run.
    pub fn start(id: &str, name: &str, bind: SocketAddr) -> Option<Announcer> {
        if bind.ip().is_loopback() {
            tracing::debug!(
                "listening on {bind} only, so not announcing the server on the network"
            );
            return None;
        }
        let info = match service_info(id, name, bind) {
            Ok(info) => info,
            Err(err) => {
                tracing::warn!("couldn't announce the server on the network: {err}");
                return None;
            }
        };
        let daemon = match ServiceDaemon::new() {
            Ok(daemon) => daemon,
            Err(err) => {
                tracing::warn!("couldn't start multicast DNS to announce the server: {err}");
                return None;
            }
        };
        // Bound to an IPv4 address (the default 0.0.0.0), Watchip isn't
        // reachable over IPv6, so don't hand out IPv6 addresses.
        if bind.is_ipv4()
            && let Err(err) = daemon.disable_interface(IfKind::IPv6)
        {
            tracing::debug!("couldn't leave out IPv6 interfaces: {err}");
        }
        let fullname = info.get_fullname().to_string();
        if let Err(err) = daemon.register(info) {
            tracing::warn!("couldn't announce the server on the network: {err}");
            let _ = daemon.shutdown();
            return None;
        }
        tracing::info!("announcing the server on the local network as \"{fullname}\"");
        Some(Announcer { daemon, fullname })
    }

    /// Tells the network the server is going away, then stops.
    pub fn stop(self) {
        if let Ok(done) = self.daemon.unregister(&self.fullname) {
            let _ = done.recv_timeout(std::time::Duration::from_secs(1));
        }
        let _ = self.daemon.shutdown();
    }
}

/// The announcement: instance "<name> (<first 8 characters of the id>)" so
/// two servers with the default name don't clash, on its own host name so
/// it never claims the computer's.
pub fn service_info(id: &str, name: &str, bind: SocketAddr) -> Result<ServiceInfo, mdns_sd::Error> {
    let short_id: String = id
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(8)
        .collect();
    let suffix = format!(" ({short_id})");
    let name = name.trim();
    let name = if name.is_empty() { "Watchip" } else { name };
    let instance = format!(
        "{}{suffix}",
        truncate(name, MAX_INSTANCE_NAME - suffix.len())
    );
    let host = format!("watchip-{}.local.", short_id.to_ascii_lowercase());
    let api_version = crate::API_VERSION.to_string();
    let properties = [
        ("id", id),
        ("name", truncate(name, MAX_TXT_NAME)),
        ("version", crate::VERSION),
        ("api", api_version.as_str()),
    ];
    let info = if bind.ip().is_unspecified() {
        ServiceInfo::new(
            SERVICE_TYPE,
            &instance,
            &host,
            (),
            bind.port(),
            &properties[..],
        )?
        .enable_addr_auto()
    } else {
        let ip: IpAddr = bind.ip();
        ServiceInfo::new(
            SERVICE_TYPE,
            &instance,
            &host,
            ip,
            bind.port(),
            &properties[..],
        )?
    };
    Ok(info)
}

/// The longest start of `text` that fits in `max` bytes.
fn truncate(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].trim_end()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0f8c2e4a-9b1d-4c3e-8a57-2d6f1e9b3c40";

    #[test]
    fn announces_id_name_and_version() {
        let info = service_info(ID, "Living room", "0.0.0.0:8460".parse().unwrap()).unwrap();
        assert_eq!(info.get_type(), SERVICE_TYPE);
        assert_eq!(
            info.get_fullname(),
            "Living room (0f8c2e4a)._watchip._tcp.local."
        );
        assert_eq!(info.get_hostname(), "watchip-0f8c2e4a.local.");
        assert_eq!(info.get_port(), 8460);
        assert!(info.is_addr_auto());
        assert_eq!(info.get_property_val_str("id"), Some(ID));
        assert_eq!(info.get_property_val_str("name"), Some("Living room"));
        assert_eq!(info.get_property_val_str("version"), Some(crate::VERSION));
        assert_eq!(info.get_property_val_str("api"), Some("1"));
    }

    #[test]
    fn a_fixed_address_is_announced_as_it_is() {
        let info = service_info(ID, "Watchip", "192.168.1.20:9000".parse().unwrap()).unwrap();
        assert!(!info.is_addr_auto());
        assert_eq!(info.get_port(), 9000);
        let addresses: Vec<String> = info
            .get_addresses_v4()
            .iter()
            .map(|a| a.to_string())
            .collect();
        assert_eq!(addresses, vec!["192.168.1.20"]);
    }

    #[test]
    fn long_and_odd_names_still_fit() {
        let long = "Välkommen till biografen i källaren hos familjen Andersson-Lindqvist";
        let info = service_info(ID, long, "0.0.0.0:8460".parse().unwrap()).unwrap();
        let instance = info
            .get_fullname()
            .strip_suffix("._watchip._tcp.local.")
            .unwrap();
        assert!(instance.len() <= MAX_INSTANCE_NAME, "{instance}");
        assert!(instance.ends_with(" (0f8c2e4a)"));
        // Dots are escaped rather than splitting the name into labels.
        let dotted = service_info(ID, "media.home", "0.0.0.0:8460".parse().unwrap()).unwrap();
        assert!(dotted.get_fullname().ends_with("._watchip._tcp.local."));
        let blank = service_info(ID, "  ", "0.0.0.0:8460".parse().unwrap()).unwrap();
        assert!(blank.get_fullname().starts_with("Watchip (0f8c2e4a)."));
    }
}
