use std::{array, str::FromStr, sync::Arc};

use once_cell::sync::Lazy;
use regex::Regex;
use rosc::{OscBundle, OscType};
use sranipal::SRanipalExpression;

use crate::FaceSetup;

#[cfg(feature = "alvr")]
use self::alvr::AlvrReceiver;

#[cfg(feature = "babble")]
use self::babble::BabbleEtvrReceiver;

#[cfg(feature = "openxr")]
use self::openxr::OpenXrReceiver;

use self::unified::{CombinedExpression, UnifiedExpressions, UnifiedTrackingData, NUM_ALL_SHAPES};

use super::{
    ext_oscjson::{MysteryParam, OscJsonNode},
    AppState,
};

use strum::IntoEnumIterator;
use strum::{EnumCount, EnumIs};

#[cfg(feature = "alvr")]
mod alvr;
#[cfg(feature = "babble")]
mod babble;
mod face2_fb;
mod android;
#[cfg(feature = "openxr")]
mod htc;
#[cfg(feature = "openxr")]
mod openxr;
mod sranipal;
pub mod unified;

trait FaceReceiver {
    fn start_loop(&mut self);
    fn receive(&mut self, _data: &mut UnifiedTrackingData, _: &mut AppState);
}

struct DummyReceiver;

impl FaceReceiver for DummyReceiver {
    fn start_loop(&mut self) {}
    fn receive(&mut self, _data: &mut UnifiedTrackingData, _: &mut AppState) {}
}

#[derive(EnumIs)]
pub(super) enum FtParams {
    /// VRC native face tracking (/tracking/face/v1)
    VrcFaceV1,
    /// Parameter-based OSC face tracking
    ParamBased(Box<[Option<MysteryParam>; NUM_ALL_SHAPES]>),
}

pub struct ExtTracking {
    pub data: UnifiedTrackingData,
    params: FtParams,
    receiver: Box<dyn FaceReceiver>,
}

impl ExtTracking {
    pub fn new(setup: FaceSetup) -> Self {
        let default_combined: Vec<CombinedExpression> = vec![];
        let default_unified = vec![
            UnifiedExpressions::EyeLookOutRight,
            UnifiedExpressions::EyeLookInRight,
            UnifiedExpressions::EyeLookUpRight,
            UnifiedExpressions::EyeLookDownRight,
            UnifiedExpressions::EyeLookOutLeft,
            UnifiedExpressions::EyeLookInLeft,
            UnifiedExpressions::EyeLookUpLeft,
            UnifiedExpressions::EyeLookDownLeft,
            UnifiedExpressions::EyeClosedRight,
            UnifiedExpressions::EyeDilationRight,
            UnifiedExpressions::EyeClosedLeft,
            UnifiedExpressions::EyeDilationLeft,
            UnifiedExpressions::EyeConstrictRight,
            UnifiedExpressions::EyeConstrictLeft,
            UnifiedExpressions::EyeSquintRight,
            UnifiedExpressions::EyeSquintLeft,
            UnifiedExpressions::EyeWideRight,
            UnifiedExpressions::EyeWideLeft,
            UnifiedExpressions::BrowPinchRight,
            UnifiedExpressions::BrowPinchLeft,
            UnifiedExpressions::BrowLowererRight,
            UnifiedExpressions::BrowLowererLeft,
            UnifiedExpressions::BrowInnerUpRight,
            UnifiedExpressions::BrowInnerUpLeft,
            UnifiedExpressions::BrowOuterUpRight,
            UnifiedExpressions::BrowOuterUpLeft,
            UnifiedExpressions::NasalDilationRight,
            UnifiedExpressions::NasalDilationLeft,
            UnifiedExpressions::NasalConstrictRight,
            UnifiedExpressions::NasalConstrictLeft,
            UnifiedExpressions::CheekSquintRight,
            UnifiedExpressions::CheekSquintLeft,
            UnifiedExpressions::CheekPuffRight,
            UnifiedExpressions::CheekPuffLeft,
            UnifiedExpressions::CheekSuckRight,
            UnifiedExpressions::CheekSuckLeft,
            UnifiedExpressions::JawOpen,
            UnifiedExpressions::JawRight,
            UnifiedExpressions::JawLeft,
            UnifiedExpressions::JawForward,
            UnifiedExpressions::JawBackward,
            UnifiedExpressions::JawClench,
            UnifiedExpressions::JawMandibleRaise,
            UnifiedExpressions::MouthClosed,
            UnifiedExpressions::LipSuckUpperRight,
            UnifiedExpressions::LipSuckUpperLeft,
            UnifiedExpressions::LipSuckLowerRight,
            UnifiedExpressions::LipSuckLowerLeft,
            UnifiedExpressions::LipSuckCornerRight,
            UnifiedExpressions::LipSuckCornerLeft,
            UnifiedExpressions::LipFunnelUpperRight,
            UnifiedExpressions::LipFunnelUpperLeft,
            UnifiedExpressions::LipFunnelLowerRight,
            UnifiedExpressions::LipFunnelLowerLeft,
            UnifiedExpressions::LipPuckerUpperRight,
            UnifiedExpressions::LipPuckerUpperLeft,
            UnifiedExpressions::LipPuckerLowerRight,
            UnifiedExpressions::LipPuckerLowerLeft,
            UnifiedExpressions::MouthUpperUpRight,
            UnifiedExpressions::MouthUpperUpLeft,
            UnifiedExpressions::MouthUpperDeepenRight,
            UnifiedExpressions::MouthUpperDeepenLeft,
            UnifiedExpressions::NoseSneerRight,
            UnifiedExpressions::NoseSneerLeft,
            UnifiedExpressions::MouthLowerDownRight,
            UnifiedExpressions::MouthLowerDownLeft,
            UnifiedExpressions::MouthUpperRight,
            UnifiedExpressions::MouthUpperLeft,
            UnifiedExpressions::MouthLowerRight,
            UnifiedExpressions::MouthLowerLeft,
            UnifiedExpressions::MouthCornerPullRight,
            UnifiedExpressions::MouthCornerPullLeft,
            UnifiedExpressions::MouthCornerSlantRight,
            UnifiedExpressions::MouthCornerSlantLeft,
            UnifiedExpressions::MouthFrownRight,
            UnifiedExpressions::MouthFrownLeft,
            UnifiedExpressions::MouthStretchRight,
            UnifiedExpressions::MouthStretchLeft,
            UnifiedExpressions::MouthDimpleRight,
            UnifiedExpressions::MouthDimpleLeft,
            UnifiedExpressions::MouthRaiserUpper,
            UnifiedExpressions::MouthRaiserLower,
            UnifiedExpressions::MouthPressRight,
            UnifiedExpressions::MouthPressLeft,
            UnifiedExpressions::MouthTightenerRight,
            UnifiedExpressions::MouthTightenerLeft,
            UnifiedExpressions::TongueOut,
            UnifiedExpressions::TongueUp,
            UnifiedExpressions::TongueDown,
            UnifiedExpressions::TongueRight,
            UnifiedExpressions::TongueLeft,
            UnifiedExpressions::TongueRoll,
            UnifiedExpressions::TongueBendDown,
            UnifiedExpressions::TongueCurlUp,
            UnifiedExpressions::TongueSquish,
            UnifiedExpressions::TongueFlat,
            UnifiedExpressions::TongueTwistRight,
            UnifiedExpressions::TongueTwistLeft,
            UnifiedExpressions::SoftPalateClose,
            UnifiedExpressions::ThroatSwallow,
            UnifiedExpressions::NeckFlexRight,
            UnifiedExpressions::NeckFlexLeft,
        ];

        let mut params = Box::new(array::from_fn(|_| None));

        for e in default_combined.into_iter() {
            let name: &str = e.into();
            let new = MysteryParam {
                name: name.into(),
                main_address: Some(format!("FT/v2/{}", name).into()),
                addresses: array::from_fn(|_| None),
                neg_address: None,
                num_bits: 0,
                last_value: 0.,
                last_bits: [false; 8],
            };
            params[e as usize] = Some(new);
        }

        for e in default_unified.into_iter() {
            let name: &str = e.into();
            let new = MysteryParam {
                name: name.into(),
                main_address: Some(format!("FT/v2/{}", name).into()),
                addresses: array::from_fn(|_| None),
                neg_address: None,
                num_bits: 0,
                last_value: 0.,
                last_bits: [false; 8],
            };
            params[e as usize] = Some(new);
        }

        let receiver: Box<dyn FaceReceiver> = match setup {
            FaceSetup::Dummy => Box::new(DummyReceiver {}),
            #[cfg(feature = "alvr")]
            FaceSetup::Alvr => Box::new(AlvrReceiver::new()),
            #[cfg(feature = "openxr")]
            FaceSetup::Openxr => Box::new(OpenXrReceiver::new()),
            #[cfg(feature = "babble")]
            FaceSetup::Babble { listen } => Box::new(BabbleEtvrReceiver::new(listen)),
        };

        let mut me = Self {
            data: UnifiedTrackingData::default(),
            params: FtParams::ParamBased(params),
            receiver,
        };

        log::info!("--- Default params ---");
        me.print_params();

        me.receiver.start_loop();

        me
    }

    pub fn step(&mut self, state: &mut AppState, bundle: &mut OscBundle) {
        let motion = matches!(state.params.get("Motion"), Some(OscType::Int(1)));
        let face_override = matches!(state.params.get("FaceFreeze"), Some(OscType::Bool(true)));
        let afk = matches!(state.params.get("AFK"), Some(OscType::Bool(true)))
            || matches!(state.params.get("IsAfk"), Some(OscType::Bool(true)));

        if afk {
            log::debug!("AFK");
        } else if motion ^ face_override {
            log::debug!("Freeze");
        } else {
            self.receiver.receive(&mut self.data, state);
            if self.params.is_param_based() {
                self.data.calc_combined(state);
            }
        }

        if matches!(state.params.get("FacePause"), Some(OscType::Bool(true))) {
            log::debug!("FacePause");
            return;
        }

        self.data.apply_to_bundle(&mut self.params, bundle);
    }

    pub fn vrc_face_v1_params(&mut self) {
        self.params = FtParams::VrcFaceV1;
    }

    pub fn params_from_osc_json(&mut self, avatar_node: &OscJsonNode) {
        let mut params = Box::new(array::from_fn(|_| None));
        let Some(parameters) = avatar_node.get("parameters") else {
            log::warn!("oscjson: Could not read /avatar/parameters");
            return;
        };

        self.process_node_recursive(&mut params, "parameters", parameters);
        self.print_params();

        self.params = FtParams::ParamBased(params);
    }

    fn should_ignore_path(&self, node: &OscJsonNode) -> bool {
        let ignored_paths = vec!["OSCm"];
        let full_path = node.full_path.as_ref();
        for ignored_path in ignored_paths {
            if full_path.contains(ignored_path) {
                return true;
            }
        }
        false
    }

    fn process_node_recursive(
        &mut self,
        params: &mut [Option<MysteryParam>; NUM_ALL_SHAPES],
        name: &str,
        node: &OscJsonNode,
    ) -> Option<()> {
        static FT_PARAMS_REGEX: Lazy<Regex> =
            Lazy::new(|| Regex::new(r"^(.+?)(Negative|\d+)?$").unwrap());

        if self.should_ignore_path(node) {
            return None;
        }

        if let Some(contents) = node.contents.as_ref() {
            log::debug!("Checking {}", name);
            for (name, node) in contents.iter() {
                let _ = self.process_node_recursive(params, name, node);
            }
            return None;
        }

        if let Some(m) = FT_PARAMS_REGEX.captures(name) {
            let main: Arc<str> = m[1].into();

            log::debug!("Param: {}", name);
            let idx = UnifiedExpressions::from_str(&main)
                .map(|e| e as usize)
                .or_else(|_| CombinedExpression::from_str(&main).map(|e| e as usize))
                .or_else(|_| SRanipalExpression::from_str(&main).map(|e| e as usize))
                .ok()?;

            log::debug!(
                "Match: {}",
                UnifiedExpressions::iter()
                    .nth(idx)
                    .map(|e| format!("UnifiedExpressions::{:?}", e))
                    .or_else(|| CombinedExpression::iter()
                        .nth(idx - UnifiedExpressions::COUNT)
                        .map(|e| format!("CombinedExpression::{:?}", e)))
                    .or_else(|| Some("None".to_string()))
                    .unwrap()
            );

            let create = params[idx].is_none();

            if create {
                let new = MysteryParam {
                    name: main.clone(),
                    main_address: None,
                    addresses: array::from_fn(|_| None),
                    neg_address: None,
                    num_bits: 0,
                    last_value: 0.,
                    last_bits: [false; 8],
                };
                params[idx] = Some(new);
            };

            let stored = params[idx].as_mut().unwrap();
            match m.get(2).map(|s| s.as_str()) {
                Some("Negative") => {
                    let addr = &node.full_path.as_ref()[super::PARAM_PREFIX.len()..];
                    stored.neg_address = Some(addr.into());
                }
                Some(digit) => {
                    let digit = digit.parse::<f32>().unwrap();
                    let idx = digit.log2() as usize;
                    let addr = &node.full_path.as_ref()[super::PARAM_PREFIX.len()..];
                    stored.num_bits = stored.num_bits.max(idx + 1);
                    stored.addresses[idx] = Some(addr.into());
                }
                None => {
                    let addr = &node.full_path.as_ref()[super::PARAM_PREFIX.len()..];
                    stored.main_address = Some(addr.into());
                }
            }
        }
        None
    }

    fn print_params(&self) {
        match &self.params {
            FtParams::VrcFaceV1 => log::info!("Using VRC native UnifiedExpressions set."),
            FtParams::ParamBased(params) => {
                for v in params.iter().filter_map(|p| p.as_ref()) {
                    let mut elems = vec![];

                    if v.main_address.is_some() {
                        elems.push("float".into())
                    }
                    if v.num_bits > 0 {
                        elems.push(if v.num_bits > 1 {
                            format!("{} bit", v.num_bits)
                        } else {
                            format!("{} bits", v.num_bits)
                        });
                    }
                    if v.neg_address.is_some() {
                        elems.push("neg".into());
                    }
                    log::info!("{}: {}", v.name, elems.join(" + "))
                }
            }
        }
    }
}
