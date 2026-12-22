//! Finding Cast devices on the local network with multicast DNS, the way
//! phones do: every Chromecast (and TV with Chromecast built in) announces
//! `_googlecast._tcp.local.`.
//!
//! Multicast only reaches devices on the server's own network: a Docker
//! container needs host networking (`network_mode: host`) for this, or the
//! devices have to be added by address under Settings.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};

use mdns_sd::{ResolvedService, ServiceDaemon, ServiceEvent};

use super::Device;

const SERVICE: &str = "_googlecast._tcp.local.";
/// `ca` bit for devices that show video (speakers and audio groups don't).
const VIDEO_OUT: u64 = 0x01;

#[derive(Debug, Clone, Default)]
pub enum DiscoveryState {
    #[default]
    Off,
    Running,
    Failed(String),
}

#[derive(Default)]
pub struct Discovery {
    state: Mutex<DiscoveryState>,
    /// Found devices by their mDNS name.
    found: Mutex<HashMap<String, Device>>,
    daemon: Mutex<Option<ServiceDaemon>>,
}

impl Discovery {
    pub fn state(&self) -> DiscoveryState {
        self.state.lock().unwrap().clone()
    }

    pub fn devices(&self) -> Vec<Device> {
        self.found.lock().unwrap().values().cloned().collect()
    }

    /// Starts browsing in the background; devices come and go as they
    /// announce themselves.
    pub fn start(self: &Arc<Self>) {
        let daemon = match ServiceDaemon::new() {
            Ok(daemon) => daemon,
            Err(err) => return self.fail(format!("couldn't start multicast DNS: {err}")),
        };
        let events = match daemon.browse(SERVICE) {
            Ok(events) => events,
            Err(err) => return self.fail(format!("couldn't look for Chromecasts: {err}")),
        };
        *self.daemon.lock().unwrap() = Some(daemon);
        *self.state.lock().unwrap() = DiscoveryState::Running;
        let this = Arc::downgrade(self);
        tokio::spawn(async move {
            while let Ok(event) = events.recv_async().await {
                let Some(this) = this.upgrade() else { break };
                match event {
                    ServiceEvent::ServiceResolved(service) => {
                        if let Some(device) = device_from(&service) {
                            let mut found = this.found.lock().unwrap();
                            if !found.contains_key(&service.fullname) {
                                tracing::info!(
                                    "found Chromecast \"{}\" at {}",
                                    device.name,
                                    device.address
                                );
                            }
                            found.insert(service.fullname.clone(), device);
                        }
                    }
                    ServiceEvent::ServiceRemoved(_, fullname) => {
                        if let Some(device) = this.found.lock().unwrap().remove(&fullname) {
                            tracing::debug!("Chromecast \"{}\" went away", device.name);
                        }
                    }
                    _ => {}
                }
            }
        });
    }

    fn fail(&self, message: String) {
        tracing::warn!("{message}; Chromecasts can still be added by address in Settings");
        *self.state.lock().unwrap() = DiscoveryState::Failed(message);
    }

    pub fn stop(&self) {
        if let Some(daemon) = self.daemon.lock().unwrap().take() {
            let _ = daemon.shutdown();
        }
    }
}

/// A video device from its announcement; None for speakers, groups and
/// announcements without an address.
fn device_from(service: &ResolvedService) -> Option<Device> {
    let txt = |key: &str| {
        service
            .txt_properties
            .get_property_val_str(key)
            .map(str::trim)
            .filter(|v| !v.is_empty())
    };
    if let Some(capabilities) = txt("ca").and_then(|ca| ca.parse::<u64>().ok())
        && capabilities & VIDEO_OUT == 0
    {
        return None;
    }
    // Prefer IPv4: it's what home networks route reliably.
    let ip: IpAddr = service
        .get_addresses_v4()
        .into_iter()
        .min()
        .map(IpAddr::V4)
        .or_else(|| service.addresses.iter().map(|a| a.to_ip_addr()).min())?;
    let addr = SocketAddr::new(ip, service.port);
    let id = txt("id")
        .map(|id| id.to_ascii_lowercase().replace('-', ""))
        .filter(|id| id.chars().all(|c| c.is_ascii_alphanumeric()))
        .unwrap_or_else(|| super::address_id(&addr.to_string()));
    let name = txt("fn")
        .map(str::to_string)
        .unwrap_or_else(|| mdns_sd::instance_name_unescaped(&service.fullname));
    Some(Device {
        id,
        name,
        model: txt("md").map(str::to_string),
        address: addr.to_string(),
        manual: false,
    })
}
