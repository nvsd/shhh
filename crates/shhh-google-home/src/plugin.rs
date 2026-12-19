//! Google Home as an official Shhh plugin. The manifest is `plugin.json` beside this crate
//! (runtime `builtin`, connector `google-home`); the catalog in `shhh-plugin` reads the same file.
//! [`call`] runs its tools.

use serde_json::{Value, json};
use shhh_plugin::Manifest;
use shhh_sync::EngineHandle;

use crate::foyer::{self, Change, Client, Device};

/// The plugin's `plugin.json`, as shipped.
pub const MANIFEST: &str = include_str!("../plugin.json");

/// The parsed manifest.
pub fn manifest() -> Manifest {
    // Checked in the repo and parsed on first run; a bad one is caught there.
    Manifest::from_json(MANIFEST).expect("shhh-google-home plugin.json")
}

/// The tools as `(name, description, input schema)`.
pub fn tools() -> impl Iterator<Item = (String, String, Value)> {
    let tools = manifest().contributes.tools;
    tools.into_vec().into_iter().map(|t| (t.name.into(), t.description.into(), t.input.unwrap_or_else(|| json!({"type": "object", "properties": {}}))))
}

/// Runs one of the plugin's tools.
pub async fn call(engine: &EngineHandle, name: &str, input: &Value) -> Result<Value, String> {
    let secret = crate::secret(engine)
        .await
        .ok_or("Google Home isn't set up. Run `shhh-cli google-home` on the Mac to sign in.")?;
    let client = Client::new(secret);
    match name {
        "home_devices" => devices(&client).await,
        "home_control" => control(&client, input).await,
        "home_routines" => {
            let home = first_home(&client).await?;
            Ok(json!({ "routines": client.routines(&home).await? }))
        }
        "home_run_routine" => run_routine(&client, input["name"].as_str().unwrap_or_default()).await,
        _ => Err(format!("Google Home has no tool called {name}.")),
    }
}

async fn devices(client: &Client) -> Result<Value, String> {
    let graph = client.home_graph().await?;
    let ids: Vec<&str> = graph.devices.iter().map(|d| d.id.as_str()).collect();
    let states = client.states(&ids).await?;
    let devices: Vec<Value> = graph
        .devices
        .iter()
        .map(|d| {
            let mut v = json!(d);
            if let Some(st) = states.iter().find(|s| s.id == d.id) {
                v["state"] = json!(st);
            }
            v
        })
        .collect();
    Ok(json!({ "homes": graph.homes, "devices": devices }))
}

async fn first_home(client: &Client) -> Result<String, String> {
    let graph = client.home_graph().await?;
    graph.homes.into_iter().next().map(|h| h.id).ok_or_else(|| "This Google account has no home.".into())
}

async fn run_routine(client: &Client, name: &str) -> Result<Value, String> {
    let home = first_home(client).await?;
    let routines = client.routines(&home).await?;
    let wanted = name.trim().to_lowercase();
    let routine = routines
        .iter()
        .find(|r| r.name.to_lowercase() == wanted)
        .or_else(|| routines.iter().find(|r| !wanted.is_empty() && r.name.to_lowercase().contains(&wanted)))
        .ok_or_else(|| format!("There's no routine called {name}."))?;
    if !routine.on_demand {
        return Err(format!("{} runs on its schedule or a condition; it can't be started on demand.", routine.name));
    }
    let started = client.run_routine(&home, routine).await?;
    Ok(json!({ "routine": routine.name, "started": started }))
}

/// The capability an action needs.
fn needs(action: &str) -> Option<&'static str> {
    Some(match action {
        "on" | "off" => "on_off",
        "brightness" => "brightness",
        "color_temperature" => "color_temperature",
        "volume" | "mute" | "unmute" => "volume",
        "lock" | "unlock" => "lock",
        "play" | "pause" | "stop" => "media",
        "thermostat" => "thermostat",
        _ => return None,
    })
}

async fn control(client: &Client, input: &Value) -> Result<Value, String> {
    let action = input["action"].as_str().unwrap_or_default();
    let need = needs(action).ok_or_else(|| format!("Google Home can't do \"{action}\"."))?;
    let value = input["value"].as_f64();
    let graph = client.home_graph().await?;
    let chosen = select(&graph.devices, input)?;
    let able: Vec<&Device> = chosen.iter().copied().filter(|d| d.can(need)).collect();
    if able.is_empty() {
        let names: Vec<&str> = chosen.iter().map(|d| d.name.as_str()).collect();
        return Err(format!("None of {} can do {action}.", names.join(", ")));
    }
    // Opening a door is one named lock at a time, never a room's or every lock.
    if action == "unlock" && able.len() != 1 {
        let names: Vec<&str> = able.iter().map(|d| d.name.as_str()).collect();
        return Err(format!("Unlock one lock at a time, by name: {}.", names.join(", ")));
    }
    let mut done = Vec::new();
    let mut failed = Vec::new();
    for device in able {
        let outcome = match change(client, device, action, value, input["mode"].as_str(), input["pin"].as_str()).await {
            Ok(change) => client.update(device, &change).await,
            Err(e) => Err(e),
        };
        match outcome {
            Ok(state) => done.push(json!({ "device": device.name, "room": device.room, "state": state })),
            Err(e) => failed.push(json!({ "device": device.name, "error": e })),
        }
    }
    Ok(json!({ "done": done, "failed": failed }))
}

async fn change(
    client: &Client,
    device: &Device,
    action: &str,
    value: Option<f64>,
    mode: Option<&str>,
    pin: Option<&str>,
) -> Result<Change, String> {
    let need_value = || value.ok_or_else(|| format!("{action} needs a value."));
    let one = |trait_name, field, v| Change { trait_name, fields: vec![(field, v)] };
    Ok(match action {
        "on" | "off" => one("onOff", "onOff", foyer::flag(action == "on")),
        "brightness" => one("brightness", "brightness", foyer::number(need_value()?.clamp(0.0, 100.0).round())),
        "color_temperature" => one("color", "colorTemperature", foyer::number(need_value()?.round())),
        "volume" => one("volume", "currentVolume", foyer::number(need_value()?.clamp(0.0, 100.0).round())),
        "mute" | "unmute" => one("volume", "isMuted", foyer::flag(action == "mute")),
        "lock" => one("lockUnlock", "isLocked", foyer::flag(true)),
        // A lock with a PIN in Google Home answers a bare unlock with a challenge; the PIN goes
        // beside it. Never kept or logged.
        "unlock" => {
            let mut fields = vec![("isLocked", foyer::flag(false))];
            if let Some(pin) = pin.map(str::trim).filter(|p| !p.is_empty()) {
                fields.push(("pin", foyer::text(pin)));
            }
            Change { trait_name: "lockUnlock", fields }
        }
        "play" | "pause" | "stop" => {
            let state = match action {
                "play" => "playing",
                "pause" => "paused",
                _ => "stopped",
            };
            one("mediaState", "playbackState", foyer::text(state))
        }
        // Nest takes the setpoint in the unit it shows, and only with the mode beside it.
        "thermostat" => {
            let now = client.states(&[device.id.as_str()]).await?.into_iter().next().unwrap_or_default();
            let mode = mode.map(str::to_owned).or(now.thermostat_mode).unwrap_or_else(|| "heat".into());
            let mut fields = vec![("mode", foyer::text(&mode))];
            if let Some(c) = value {
                let shown = if now.unit.as_deref().unwrap_or("F").eq_ignore_ascii_case("F") {
                    (c * 9.0 / 5.0 + 32.0).round()
                } else {
                    (c * 2.0).round() / 2.0
                };
                fields.push(("thermostatTemperatureSetpoint", foyer::number(shown)));
            }
            Change { trait_name: "temperatureSetting", fields }
        }
        _ => return Err(format!("Google Home can't do \"{action}\".")),
    })
}

/// The devices `device`, `room` and `type` name together. A name matches exactly first, then
/// by containing the words; a type matches with or without a plural `s`.
fn select<'a>(devices: &'a [Device], input: &Value) -> Result<Vec<&'a Device>, String> {
    let get = |k: &str| input[k].as_str().map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty());
    let (name, room, kind) = (get("device"), get("room"), get("type"));
    if name.is_none() && room.is_none() && kind.is_none() {
        return Err("Say which device, room or type of device.".into());
    }
    let mut picked: Vec<&Device> = devices
        .iter()
        .filter(|d| room.as_ref().is_none_or(|r| d.room.as_deref().is_some_and(|dr| dr.to_lowercase() == *r)))
        .filter(|d| kind.as_ref().is_none_or(|k| d.kind == *k || d.kind == k.trim_end_matches('s')))
        .collect();
    if let Some(name) = &name {
        let exact: Vec<&Device> = picked.iter().copied().filter(|d| d.name.to_lowercase() == *name).collect();
        picked = if exact.is_empty() {
            picked.into_iter().filter(|d| d.name.to_lowercase().contains(name.as_str())).collect()
        } else {
            exact
        };
    }
    if picked.is_empty() {
        return Err("No Google Home device matches that. Call home_devices to see their names.".into());
    }
    Ok(picked)
}
