//! The single player command thread and the native bridge translation.

use crate::core::bridge::{BridgeCall, FENCE_PROPERTY};
use crate::core::props::Prop;
use crate::core::types::{CommandId, PlayerCommand, PlayerReply, QueryKind};
use crate::session::SessionError;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, Weak};
use velox_player::{MpvBridge, PlayerConfig, PlayerError, PropertyFormat, PropertyValue};

/// What is buffered, as JSON.
pub(crate) const CACHE_PROPERTY: &str = "demuxer-cache-state";

pub(crate) enum PlayerMsg {
    Command {
        id: CommandId,
        command: PlayerCommand,
    },
    Stop,
}

/// Sets the options a new player starts with. A `libmpv` without the Metal
/// context refuses it, and then draws as it would without the preference.
pub(crate) fn set_initial_options(
    bridge: &Arc<dyn MpvBridge>,
    config: &PlayerConfig,
    cache_dir: &Path,
) -> Result<(), SessionError> {
    let fail = |error| SessionError::Player(PlayerError::Bridge(error));
    let mut metal_refused = false;
    for (name, value) in config.to_mpv_options() {
        if let Err(error) = bridge.set_option(&name, &value) {
            if !(config.prefer_metal && name == "gpu-context") {
                return Err(fail(error));
            }
            tracing::warn!(%error, "no Metal context in this libmpv, using MoltenVK");
            metal_refused = true;
        }
    }
    if metal_refused {
        let plain = PlayerConfig {
            prefer_metal: false,
            ..config.clone()
        }
        .to_mpv_options();
        for name in ["gpu-api", "gpu-context"] {
            if let Some(value) = plain.get(name) {
                bridge.set_option(name, value).map_err(fail)?;
            }
        }
    }
    if let Some(dir) = crate::shader_cache::prepare(cache_dir) {
        // Only speed is at stake, so playback never fails over it.
        if let Err(error) = bridge.set_option("gpu-shader-cache-dir", &dir.to_string_lossy()) {
            tracing::warn!(%error, "compiled shaders are not kept");
        }
    }
    Ok(())
}

pub(crate) fn observe_properties(bridge: &Arc<dyn MpvBridge>) -> Result<(), String> {
    for &name in QueryKind::Full.properties() {
        if name == "seeking" {
            continue;
        }
        let format = match name {
            "eof-reached" | "paused-for-cache" | "seekable" => PropertyFormat::Flag,
            "duration" | "time-pos" | "demuxer-cache-time" | "container-fps" => {
                PropertyFormat::Double
            }
            "chapter" => PropertyFormat::Int64,
            _ => PropertyFormat::String,
        };
        bridge.observe_property(name, format)?;
    }
    bridge.observe_property(CACHE_PROPERTY, PropertyFormat::String)?;
    bridge.observe_property(FENCE_PROPERTY, PropertyFormat::String)?;
    Ok(())
}

fn parse_query_value(name: &str, text: Option<String>) -> Option<PropertyValue> {
    let text = text?;
    let value = match name {
        "eof-reached" | "paused-for-cache" | "seekable" | "seeking" => match text.as_str() {
            "yes" | "true" | "1" => PropertyValue::Flag(true),
            "no" | "false" | "0" => PropertyValue::Flag(false),
            _ => return None,
        },
        "duration" | "time-pos" | "demuxer-cache-time" | "container-fps" => {
            text.trim().parse::<f64>().ok().map(PropertyValue::Double)?
        }
        "chapter" => text.trim().parse::<i64>().ok().map(PropertyValue::Int64)?,
        _ => PropertyValue::Text(text),
    };
    Some(value)
}

pub(crate) fn execute(
    bridge: &Arc<dyn MpvBridge>,
    command: &PlayerCommand,
) -> Result<PlayerReply, String> {
    let is_load = matches!(command, PlayerCommand::Load(_));
    for call in command.bridge_calls() {
        match call {
            BridgeCall::SetString(name, value) => {
                if let Err(error) = bridge.set_property_string(&name, &value) {
                    if !is_load {
                        return Err(error);
                    }
                }
            }
            BridgeCall::SetBool(name, value) => {
                if let Err(error) = bridge.set_property_bool(name, value) {
                    if !is_load {
                        return Err(error);
                    }
                }
            }
            BridgeCall::SetDouble(name, value) => {
                if let Err(error) = bridge.set_property_double(name, value) {
                    if !is_load {
                        return Err(error);
                    }
                }
            }
            BridgeCall::Command(args) => {
                bridge.command(&args)?;
            }
            BridgeCall::Load(args) => {
                let entry = bridge.load_file(&args)?;
                return Ok(PlayerReply::Entry(entry));
            }
            BridgeCall::Read(props) => {
                let mut values = Vec::new();
                for &name in props {
                    let text = bridge.get_property_string(name)?;
                    if let Some(value) = parse_query_value(name, text) {
                        if let Some(prop) = Prop::parse(name, value) {
                            values.push(prop);
                        }
                    }
                }
                return Ok(PlayerReply::Props(values));
            }
        }
    }
    Ok(PlayerReply::Done)
}

pub(crate) fn spawn(
    weak: Weak<super::Inner>,
    rx: std::sync::mpsc::Receiver<PlayerMsg>,
    done: Arc<(Mutex<bool>, Condvar)>,
) -> Option<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("velox-player".into())
        .spawn(move || {
            while let Ok(message) = rx.recv() {
                match message {
                    PlayerMsg::Stop => break,
                    PlayerMsg::Command { id, command } => {
                        let Some(inner) = weak.upgrade() else {
                            break;
                        };
                        if matches!(command, PlayerCommand::AddSubtitle { .. }) {
                            inner.run_add_sub_hook();
                        }
                        let descriptor = match &command {
                            PlayerCommand::Load(params) => {
                                inner.resources.descriptor_for_url(&params.url)
                            }
                            _ => None,
                        };
                        if let Some(descriptor) = descriptor {
                            inner.resources.pass_to_player(descriptor);
                        }
                        let result =
                            match inner.bridge() {
                                Some(bridge) => {
                                    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                                        || execute(&bridge, &command),
                                    )) {
                                        Ok(result) => result,
                                        Err(_) => Err("player command panicked".into()),
                                    }
                                }
                                None => Err(PlayerError::InvalidState("player is closed".into())
                                    .to_string()),
                            };
                        inner.feed_input(crate::core::types::Input::PlayerReply { id, result });
                    }
                }
            }
            let (lock, cv) = &*done;
            *lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = true;
            cv.notify_all();
        })
        .ok()
}
