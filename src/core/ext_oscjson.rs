use log::{debug, info, warn};
use mdns_sd::{ServiceDaemon, ServiceEvent};
use reqwest::blocking::Client;
use rosc::{OscBundle, OscType};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fmt::Display,
    fs::File,
    io::{Read, Write},
    net::SocketAddr,
    rc::Rc,
    sync::Arc,
    thread,
    time::Duration,
};

use super::{bundle::AvatarBundle, folders::CONFIG_DIR};

pub struct ExtOscJson {
    mdns: ServiceDaemon,
    targets: std::sync::mpsc::Receiver<Option<SocketAddr>>,
    oscjson_addr: Option<SocketAddr>,
    client: Client,
}

// Two computers can advertise 127.0.0.1, even with the same TCP port.
// Match the local HTTP response to both the mDNS instance and our OSC destination.
fn matches_host_info(input: impl Read, instance: &str, vrc_port: u16) -> serde_json::Result<bool> {
    #[derive(Deserialize)]
    #[serde(rename_all = "SCREAMING_SNAKE_CASE")]
    struct HostInfo {
        name: String,
        osc_port: u16,
    }

    let host: HostInfo = serde_json::from_reader(input.take(64 * 1024))?;
    Ok(host.name.eq_ignore_ascii_case(instance) && host.osc_port == vrc_port)
}

fn matches_vrchat(
    client: &Client,
    addr: SocketAddr,
    instance: &str,
    vrc_port: u16,
) -> anyhow::Result<bool> {
    let response = client
        .get(format!("http://{addr}/?HOST_INFO"))
        .timeout(Duration::from_secs(1))
        .send()?
        .error_for_status()?;
    Ok(matches_host_info(response, instance, vrc_port)?)
}

fn resolve_vrchat(
    info: &mdns_sd::ResolvedService,
    client: &Client,
    vrc_port: u16,
) -> Option<SocketAddr> {
    let (instance, _) = info.get_fullname().split_once('.')?;
    if !instance.starts_with("VRChat-Client-") {
        return None;
    }
    // VRChat can advertise a local interface address as well as loopback.
    let interfaces = std::cell::LazyCell::new(|| if_addrs::get_if_addrs().unwrap_or_default());
    info.get_addresses()
        .iter()
        .map(|ip| ip.to_ip_addr())
        .filter(|ip| ip.is_loopback() || interfaces.iter().any(|i| i.ip() == *ip))
        .map(|ip| SocketAddr::new(ip, info.get_port()))
        .find(|addr| {
            matches_vrchat(client, *addr, instance, vrc_port).unwrap_or_else(|err| {
                debug!("Ignoring OSCQuery service at {addr}: {err}");
                false
            })
        })
}

impl Drop for ExtOscJson {
    fn drop(&mut self) {
        let _ = self.mdns.shutdown();
    }
}

impl ExtOscJson {
    pub fn new(vrc_port: u16) -> Self {
        let mdns = ServiceDaemon::new().unwrap();
        let events = mdns.browse("_oscjson._tcp.local.").unwrap();
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let (tx, targets) = std::sync::mpsc::channel();
        // Discovery and failed HTTP probes must not stall face tracking.
        let probe = client.clone();
        thread::spawn(move || {
            let mut current = None;
            while let Ok(event) = events.recv() {
                let target = match event {
                    ServiceEvent::ServiceResolved(info) => {
                        let Some(addr) = resolve_vrchat(&info, &probe, vrc_port) else {
                            continue;
                        };
                        current = Some(info.get_fullname().to_owned());
                        info!("Found OSCJSON service: {} @ {addr}", info.get_fullname());
                        Some(addr)
                    }
                    ServiceEvent::ServiceRemoved(_, name) if current.as_ref() == Some(&name) => {
                        current = None;
                        None
                    }
                    _ => continue,
                };
                if tx.send(target).is_err() {
                    break;
                }
            }
        });

        Self {
            mdns,
            targets,
            oscjson_addr: None,
            client,
        }
    }

    pub fn step(&mut self) -> bool {
        let mut changed = false;
        for target in self.targets.try_iter() {
            changed |= target != self.oscjson_addr;
            self.oscjson_addr = target;
        }
        changed && self.oscjson_addr.is_some()
    }

    pub fn avatar(&mut self, avatar: &AvatarIdentifier) -> Option<OscJsonNode> {
        let mut json = String::new();

        if let AvatarIdentifier::Path(path) = avatar {
            if let Err(e) = File::open(path.as_ref()).and_then(|mut f| f.read_to_string(&mut json))
            {
                log::error!("Could not read file: {:?}", e);
                return None;
            }
        } else {
            let Some(addr) = self.oscjson_addr.as_ref() else {
                warn!("No avatar oscjson address.");
                return None;
            };

            thread::sleep(Duration::from_millis(250));

            let Ok(resp) = self.client.get(format!("http://{addr}/avatar")).send() else {
                warn!("Failed to send avatar json request.");
                return None;
            };

            let Ok(text) = resp.text() else {
                warn!("No payload in avatar json response.");
                return None;
            };

            json = text;
        }

        let path = format!("{}/{}", CONFIG_DIR.as_ref(), "oscavmgr-avatar.json");
        if let Err(e) = File::create(path).and_then(|mut f| f.write_all(json.as_bytes())) {
            warn!("Could not write avatar json file: {:?}", e);
        }

        match serde_json::from_str(&json) {
            Ok(root_node) => Some(root_node),
            Err(e) => {
                warn!("Failed to deserialize avatar json: {}\n", e);
                debug!("{}", json);
                None
            }
        }
    }
}

#[derive(Debug)]
pub enum AvatarIdentifier {
    Default,
    Osc {
        uid: Rc<str>,
        name: Rc<str>,
        full_ft: bool,
    },
    Path(Rc<str>),
}

impl Display for AvatarIdentifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Default => write!(f, "Default Avatar"),
            Self::Osc { uid, name, full_ft } => write!(
                f,
                "{} ({}) - {}",
                name.as_ref(),
                uid.as_ref(),
                if *full_ft { "Native FT" } else { "Legacy FT" }
            ),
            Self::Path(path) => write!(f, "Avatar from file: {}", path.as_ref()),
        }
    }
}

#[derive(Serialize, Deserialize, Debug)]
pub struct OscJsonNode {
    #[serde(alias = "FULL_PATH")]
    pub full_path: Arc<str>,
    #[serde(alias = "ACCESS")]
    pub access: i32,
    #[serde(alias = "TYPE")]
    pub data_type: Option<Arc<str>>,
    #[serde(alias = "CONTENTS")]
    pub contents: Option<HashMap<Arc<str>, OscJsonNode>>,
    #[serde(alias = "VALUE")]
    pub value: Option<Vec<serde_json::Value>>,
}

impl OscJsonNode {
    pub fn get(&self, path: &str) -> Option<&OscJsonNode> {
        let mut node = self;
        for part in path.split('/') {
            if let Some(contents) = &node.contents {
                node = contents.get(part)?;
            } else {
                return None;
            }
        }
        Some(node)
    }

    pub fn has_vsync(&self) -> bool {
        self.get("parameters")
            .and_then(|parameters| parameters.get("VSync"))
            .is_some()
    }
}

#[derive(Clone)]
pub struct MysteryParam {
    pub name: Arc<str>,
    pub main_address: Option<Arc<str>>,
    pub addresses: [Option<Arc<str>>; 7],
    pub neg_address: Option<Arc<str>>,
    pub num_bits: usize,
    pub last_value: f32,
    pub last_bits: [bool; 8],
}

impl MysteryParam {
    pub fn send(&mut self, value: f32, bundle: &mut OscBundle) {
        if let Some(addr) = self.main_address.as_ref() {
            if (value - self.last_value).abs() > 0.01 {
                bundle.send_parameter(addr, OscType::Float(value));
                self.last_value = value;
            }
        }

        let mut value = value;
        if let Some(addr) = self.neg_address.as_ref() {
            let send_val = value < 0.;
            if self.last_bits[7] != send_val {
                bundle.send_parameter(addr, OscType::Bool(send_val));
                self.last_bits[7] = send_val;
            }
            value = value.abs();
        } else if value < 0. {
            value = 0.;
        }

        let value = (value * ((1 << self.num_bits) - 1) as f32) as i32;

        self.addresses
            .iter()
            .enumerate()
            .take(self.num_bits)
            .for_each(|(idx, param)| {
                if let Some(addr) = param.as_ref() {
                    let send_val = value & (1 << idx) != 0;
                    if self.last_bits[idx] != send_val {
                        bundle.send_parameter(addr, OscType::Bool(send_val));
                        self.last_bits[idx] = send_val;
                    }
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::matches_host_info;

    #[test]
    fn checks_the_configured_osc_port() {
        let host = br#"{"NAME":"VRChat-Client-Test","OSC_PORT":9004}"#.as_slice();
        assert!(matches_host_info(host, "VRChat-Client-Test", 9004).unwrap());
        assert!(!matches_host_info(host, "VRChat-Client-Test", 9000).unwrap());
    }

    #[test]
    fn rejects_a_different_instance_advertising_the_same_loopback_port() {
        let host = br#"{"NAME":"VRChat-Client-Local","OSC_PORT":9000}"#.as_slice();
        assert!(!matches_host_info(host, "VRChat-Client-Other", 9000).unwrap());
    }

    #[test]
    fn rejects_incomplete_or_invalid_host_info() {
        for body in [r#"{"NAME":"VRChat-Client-Test"}"#, "not OSCQuery"] {
            assert!(matches_host_info(body.as_bytes(), "VRChat-Client-Test", 9000).is_err());
        }
    }
}
