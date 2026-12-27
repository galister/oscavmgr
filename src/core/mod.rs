use colored::{Color, Colorize};
use ext_oscjson::AvatarIdentifier;
use glam::{Affine3A, Quat, Vec3};
use indicatif::MultiProgress;
use log::info;
use once_cell::sync::Lazy;
use rosc::{OscBundle, OscPacket, OscType};
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket},
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

use crate::Args;

use self::bundle::AvatarBundle;

mod bundle;
mod ext_autopilot;
mod ext_gogo;
mod ext_oscjson;
mod ext_storage;
mod ext_tracking;
mod folders;
mod oscquery;
mod watchdog;

pub mod status;

pub const PARAM_PREFIX: &str = "/avatar/parameters/";
const AVATAR_NAME_ADDR: &str = "/avatar/name";
const AVATAR_CHANGE_ADDR: &str = "/avatar/change";
const AVATAR_FULL_FT_ADDR: &str = "/avatar/avatarfullfacetracking";
const TRACK_PREFIX: &str = "/tracking/trackers/";
const INPUT_PREFIX: &str = "/input/";

pub type AvatarParameters = HashMap<Arc<str>, OscType>;

pub struct AppState {
    pub tracking: OscTrack,
    pub params: AvatarParameters,
    pub status: status::StatusBar,
    pub self_drive: Arc<AtomicBool>,
    pub delta_t: f32,
}

pub struct AvatarOsc {
    ip: IpAddr,
    osc_port: u16,
    upstream: UdpSocket,
    ext_autopilot: ext_autopilot::ExtAutoPilot,
    ext_oscjson: ext_oscjson::ExtOscJson,
    ext_storage: ext_storage::ExtStorage,
    ext_gogo: ext_gogo::ExtGogo,
    ext_tracking: ext_tracking::ExtTracking,
    _oscquery: Option<oscquery::OscQueryAdvert>,
    multi: MultiProgress,
    avatar_file: Option<Rc<str>>,
}

pub struct OscTrack {
    pub head: Affine3A,
    pub left_hand: Affine3A,
    pub right_hand: Affine3A,
    pub last_received: Instant,
}

impl AvatarOsc {
    pub fn new(mut args: Args, multi: MultiProgress) -> AvatarOsc {
        let ip = IpAddr::V4(if args.expose {
            Ipv4Addr::UNSPECIFIED
        } else {
            Ipv4Addr::LOCALHOST
        });

        let upstream = UdpSocket::bind("0.0.0.0:0").expect("bind upstream socket");
        upstream
            .connect(SocketAddr::new(ip, args.vrc_port))
            .expect("upstream connect");

        let ext_autopilot = ext_autopilot::ExtAutoPilot::new();
        let ext_storage = ext_storage::ExtStorage::new();
        let ext_gogo = ext_gogo::ExtGogo::new();
        let ext_tracking = ext_tracking::ExtTracking::new(args.face);
        let ext_oscjson = ext_oscjson::ExtOscJson::new(args.vrc_port);
        let oscquery = match oscquery::OscQueryAdvert::new(args.osc_port) {
            Ok(advert) => Some(advert),
            Err(e) => {
                log::warn!("Failed to start OSCQuery: {e:#}");
                None
            }
        };

        AvatarOsc {
            ip,
            osc_port: args.osc_port,
            upstream,
            ext_autopilot,
            ext_oscjson,
            ext_storage,
            ext_gogo,
            ext_tracking,
            _oscquery: oscquery,
            multi,
            avatar_file: args.avatar.take().map(Rc::from),
        }
    }

    pub fn send_upstream(&self, buf: &[u8]) -> std::io::Result<usize> {
        self.upstream.send(buf)
    }

    pub fn handle_messages(&mut self) {
        let ip = self.ip;
        let listener =
            UdpSocket::bind(SocketAddr::new(ip, self.osc_port)).expect("bind listener socket");

        let lo = UdpSocket::bind("0.0.0.0:0").expect("bind self socket");
        lo.connect(SocketAddr::new(ip, self.osc_port)).unwrap();
        let lo_addr = lo.local_addr().unwrap();

        let mut state = AppState {
            status: status::StatusBar::new(&self.multi),
            params: AvatarParameters::new(),
            tracking: OscTrack {
                head: Affine3A::IDENTITY,
                left_hand: Affine3A::IDENTITY,
                right_hand: Affine3A::IDENTITY,
                last_received: Instant::now(),
            },
            self_drive: Arc::new(AtomicBool::new(true)),
            delta_t: 0.011f32,
        };

        let watchdog = watchdog::Watchdog::new(state.self_drive.clone());
        watchdog.run();
        thread::spawn({
            let drive = state.self_drive.clone();
            move || loop {
                if drive.load(Ordering::Relaxed) {
                    let _ = lo.send(&[0u8; 1]);
                    thread::sleep(Duration::from_millis(11));
                } else {
                    thread::sleep(Duration::from_millis(200));
                }
            }
        });

        info!(
            "Listening for OSC messages on {}",
            listener.local_addr().unwrap()
        );

        let mut last_frame = Instant::now();
        let mut pending_avatar_change = PendingAvatarChange::default();
        let mut buf = [0u8; rosc::decoder::MTU];
        loop {
            if let Ok((size, addr)) = listener.recv_from(&mut buf) {
                if addr == lo_addr {
                    self.process(&mut state);
                    watchdog.update();
                    state.delta_t = last_frame.elapsed().as_secs_f32();
                    last_frame = Instant::now();
                    continue;
                }

                if let Ok((_, OscPacket::Message(packet))) = rosc::decoder::decode_udp(&buf[..size])
                {
                    state.status.trip_recv_counter();
                    if packet.addr.starts_with(PARAM_PREFIX) {
                        let name: Arc<str> = packet.addr[PARAM_PREFIX.len()..].into();
                        if &*name == "VSync" {
                            state.self_drive.store(false, Ordering::Relaxed);
                            self.process(&mut state);
                            state.delta_t = last_frame.elapsed().as_secs_f32();
                            last_frame = Instant::now();
                            watchdog.update();
                        } else if let Some(arg) = packet.args.into_iter().next() {
                            self.ext_storage.notify(&name, &arg);
                            self.ext_gogo.notify(&name, &arg);
                            state.params.insert(name, arg);
                        }
                    } else if packet.addr.starts_with(TRACK_PREFIX) {
                        if let [OscType::Float(x), OscType::Float(y), OscType::Float(z), OscType::Float(ex), OscType::Float(ey), OscType::Float(ez)] =
                            packet.args[..]
                        {
                            let transform = Affine3A::from_rotation_translation(
                                Quat::from_euler(glam::EulerRot::ZXY, ex, ey, ez),
                                Vec3::new(x, y, z),
                            );

                            if packet.addr[TRACK_PREFIX.len()..].starts_with("head") {
                                state.tracking.last_received = Instant::now();
                                state.tracking.head = transform;
                            } else if packet.addr[TRACK_PREFIX.len()..].starts_with("leftwrist") {
                                state.tracking.left_hand = transform;
                            } else if packet.addr[TRACK_PREFIX.len()..].starts_with("rightwrist") {
                                state.tracking.right_hand = transform;
                            }
                        }
                    } else if packet.addr.starts_with(AVATAR_CHANGE_ADDR) {
                        if let [OscType::String(uid)] = &packet.args[..] {
                            if let Some(avatar) = pending_avatar_change.set_uid(uid.as_str()) {
                                self.avatar(avatar, &mut state);
                            }
                        }
                    } else if packet.addr.starts_with(AVATAR_NAME_ADDR) {
                        if let [OscType::String(name)] = &packet.args[..] {
                            if let Some(avatar) = pending_avatar_change.set_name(name.as_str()) {
                                self.avatar(avatar, &mut state);
                            }
                        }
                    } else if packet.addr.starts_with(AVATAR_FULL_FT_ADDR) {
                        if let [OscType::Bool(full_ft)] = &packet.args[..] {
                            if let Some(avatar) = pending_avatar_change.set_full_ft(*full_ft) {
                                self.avatar(avatar, &mut state);
                            }
                        }
                    } else {
                        log::info!("Received data: {:?}", packet);
                    }
                }
            };
        }
    }

    fn avatar(&mut self, avatar: AvatarIdentifier, state: &mut AppState) {
        info!("Avatar changed: {avatar}");
        let osc_root_node = self.ext_oscjson.avatar(&avatar);

        if matches!(avatar, AvatarIdentifier::Osc { full_ft: true, .. }) {
            self.ext_tracking.vrc_face_v1_params();
        } else {
            if let Some(osc_root_node) = osc_root_node.as_ref() {
                self.ext_tracking.params_from_osc_json(osc_root_node);
            } else {
                log::warn!("Avatar uses legacy parameters, but could not retrieve those params via OSCJSON.")
            }
        }

        let mut bundle = OscBundle::new_bundle();
        self.ext_gogo.avatar(&mut bundle);
        bundle
            .serialize()
            .and_then(|buf| self.send_upstream(&buf).ok());

        state.self_drive.store(
            !osc_root_node.is_some_and(|n| {
                let has_vsync = n.has_vsync();

                let vsync_name = "VSync".color(Color::BrightYellow);

                if !has_vsync {
                    log::warn!(
                        "This avatar does not have a {} parameter, falling back to {} mode.",
                        vsync_name,
                        *DRIVE_ON,
                    );
                    log::warn!(
                        "The {} parameter helps OscAvMgr keep in sync with your avatar's animator.",
                        vsync_name
                    );
                    log::warn!(
                        "Consider implementing a {} parameter using either:",
                        vsync_name
                    );
                    log::warn!("- a bool param that flips every animator frame.");
                    log::warn!("- a float param that randomizes each animator frame.");
                }
                has_vsync
            }),
            Ordering::Relaxed,
        );
    }

    fn process(&mut self, state: &mut AppState) {
        let mut bundle = OscBundle::new_bundle();

        state
            .status
            .add_item(match state.self_drive.load(Ordering::Relaxed) {
                true => DRIVE_ON.clone(),
                false => DRIVE_OFF.clone(),
            });

        state.status.add_item(
            match state.tracking.last_received.elapsed() < Duration::from_secs(1) {
                true => TRACK_ON.clone(),
                false => TRACK_OFF.clone(),
            },
        );

        if self.ext_oscjson.step() {
            self.avatar(AvatarIdentifier::Default, state);
        } else if let Some(path) = self.avatar_file.take() {
            self.avatar(AvatarIdentifier::Path(path.clone()), state);
        }

        self.ext_storage.step(&mut bundle);
        self.ext_tracking.step(state, &mut bundle);
        self.ext_gogo.step(&state.params, &mut bundle);
        self.ext_autopilot
            .step(state, &self.ext_tracking, &mut bundle);

        if let Some(packet) = bundle.content.first() {
            if let OscPacket::Message(..) = packet {
                rosc::encoder::encode(packet)
                    .ok()
                    .and_then(|buf| self.send_upstream(&buf).ok());
                bundle.content.remove(0);
            }
        }

        state.status.trip_fps_counter();
        state.status.set_sent_count(bundle.content.len() as _);
        state.status.recv_summary();

        for bundle in bundle.content.chunks(30).map(|chunk| {
            let mut bundle = OscBundle::new_bundle();
            bundle.content.extend_from_slice(chunk);
            bundle
        }) {
            bundle
                .serialize()
                .and_then(|buf| self.send_upstream(&buf).ok());
        }

        state.status.display();
    }
}

#[derive(Default)]
struct PendingAvatarChange {
    uid: Option<Rc<str>>,
    name: Option<Rc<str>>,
    full_ft: Option<bool>,
}

impl PendingAvatarChange {
    fn try_finalize(&mut self) -> Option<AvatarIdentifier> {
        if let (Some(uid), Some(name), Some(full_ft)) =
            (self.uid.as_ref(), self.name.as_ref(), self.full_ft.as_ref())
        {
            let retval = AvatarIdentifier::Osc {
                uid: uid.clone(),
                name: name.clone(),
                full_ft: *full_ft,
            };
            *self = Self::default();
            Some(retval)
        } else {
            None
        }
    }
    fn set_uid(&mut self, uid: &str) -> Option<AvatarIdentifier> {
        if self.uid.is_some() {
            // interrupted change? reset
            *self = Self::default();
        }
        self.uid = Some(uid.into());
        self.try_finalize()
    }
    fn set_name(&mut self, name: &str) -> Option<AvatarIdentifier> {
        if self.name.is_some() {
            // interrupted change? reset
            *self = Self::default();
        }
        self.name = Some(name.into());
        self.try_finalize()
    }
    fn set_full_ft(&mut self, full_ft: bool) -> Option<AvatarIdentifier> {
        if self.full_ft.is_some() {
            // interrupted change? reset
            *self = Self::default();
        }
        self.full_ft = Some(full_ft);
        self.try_finalize()
    }
}

static DRIVE_ON: Lazy<Arc<str>> = Lazy::new(|| format!("{}", "DRIVE".color(Color::Blue)).into());
static DRIVE_OFF: Lazy<Arc<str>> = Lazy::new(|| format!("{}", "VSYNC".color(Color::Green)).into());

pub static TRACK_ON: Lazy<Arc<str>> =
    Lazy::new(|| format!("{}", "TRACK".color(Color::Green)).into());
pub static TRACK_OFF: Lazy<Arc<str>> =
    Lazy::new(|| format!("{}", "TRACK".color(Color::Red)).into());

pub static INSTRUCTIONS_START: Lazy<Arc<str>> = Lazy::new(|| {
    format!(
        "{}{}{}",
        "==".color(Color::BrightBlue),
        "Instructions".color(Color::BrightYellow),
        "================================".color(Color::BrightBlue)
    )
    .into()
});

pub static INSTRUCTIONS_END: Lazy<Arc<str>> = Lazy::new(|| {
    format!(
        "{}{}{}",
        "================================".color(Color::BrightBlue),
        "Instructions".color(Color::BrightYellow),
        "==".color(Color::BrightBlue)
    )
    .into()
});
