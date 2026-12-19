//! Foyer, the private API behind home.google.com and the Google Home app.
//!
//! Every call is a `POST` to `googlehomefoyer-pa.clients6.google.com/$rpc/google.internal.home.
//! foyer.v1.<Service>/<Method>` with `Content-Type: application/json+protobuf` and a bearer from
//! [`crate::auth`] (no API key: the bearer belongs to the Android app's project). Bodies are
//! *positional* JSON: protobuf field N is array index N-1, absent fields are `null`.
//!
//! - `StructuresService/GetHomeGraph` `[]`: homes at `[1]`; each home is `[id, name, …]` with
//!   rooms at `[5]` (`[id, _, name, [TYPE], [[[deviceId, …]], …]]`) and devices at `[6]`
//!   (`[[id, [agentId, partnerId]], _, _, name, _, hardwareType, [traits…], …]`, the person's
//!   own type for it at `[20][0]`).
//! - `HomeControlService/GetTraits` `[[[id], …]]` → `[[[[id], [[trait, [[field, value], …], params], …]], …]]`.
//! - `HomeControlService/UpdateTraits` `[[[[id, [agentId, partnerId]], [[trait, [[field, value], …]]]]]]`.
//! - `AutomationService/ListAutomations` `[structureId]` → `[[[id, _, runnable, name, …], …]]`;
//!   `ExecuteAutomation` `[structureId, automationId, null, 2]` → `["1"]` when it started.
//!
//! A value is a wrapper with the value at a slot by type: number `[null, n]`, string
//! `[null, null, s]`, bool `[null, null, null, 0|1]`.

use serde::Serialize;
use serde_json::{Value, json};

use crate::{Secret, auth};

const BASE: &str = "https://googlehomefoyer-pa.clients6.google.com/$rpc/google.internal.home.foyer.v1.";

pub struct Client {
    secret: Secret,
    http: reqwest::Client,
}

#[derive(Debug, Serialize)]
pub struct Home {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Serialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    /// `light`, `outlet`, `speaker`… : the type the person gave it, else the hardware's.
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub room: Option<String>,
    /// What it can do: `on_off`, `brightness`, `color_temperature`, `volume`, `lock`,
    /// `thermostat`, `media`.
    pub can: Vec<&'static str>,
    #[serde(skip)]
    key: Option<(String, String)>,
}

/// One device's state now. Only what it reports is set.
#[derive(Debug, Default, Serialize)]
pub struct State {
    #[serde(skip)]
    pub id: String,
    pub online: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub brightness: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color_temperature_k: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volume: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub muted: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locked: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thermostat_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub setpoint_c: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ambient_c: Option<f64>,
    /// The unit the thermostat shows, `C` or `F`.
    #[serde(skip)]
    pub unit: Option<String>,
}

pub struct HomeGraph {
    pub homes: Vec<Home>,
    pub devices: Vec<Device>,
}

#[derive(Debug, Serialize)]
pub struct Routine {
    #[serde(skip)]
    pub id: String,
    pub name: String,
    /// Whether it can be started on demand (not only by its schedule or a condition).
    pub on_demand: bool,
}

/// A change to send: one trait's fields.
pub struct Change {
    pub trait_name: &'static str,
    pub fields: Vec<(&'static str, Value)>,
}

pub fn number(n: f64) -> Value {
    json!([null, n])
}
pub fn text(s: &str) -> Value {
    json!([null, null, s])
}
pub fn flag(b: bool) -> Value {
    json!([null, null, null, u8::from(b)])
}

fn at(v: &Value, i: usize) -> &Value {
    v.get(i).unwrap_or(&Value::Null)
}
fn s(v: &Value, i: usize) -> Option<&str> {
    at(v, i).as_str()
}
fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

/// `[[field, wrapper], …]` → the wrapper for `name`.
fn field<'a>(fields: &'a Value, name: &str) -> Option<&'a Value> {
    list(fields).iter().find(|f| s(f, 0) == Some(name)).map(|f| at(f, 1))
}
fn field_num(fields: &Value, name: &str) -> Option<f64> {
    field(fields, name).and_then(|w| at(w, 1).as_f64())
}
fn field_str(fields: &Value, name: &str) -> Option<String> {
    field(fields, name).and_then(|w| s(w, 2)).map(str::to_owned)
}
fn field_bool(fields: &Value, name: &str) -> Option<bool> {
    field(fields, name).map(|w| matches!(at(w, 3), Value::Bool(true)) || at(w, 3).as_u64() == Some(1))
}

impl Device {
    pub fn can(&self, what: &str) -> bool {
        self.can.contains(&what)
    }
}

fn capabilities(traits: &[Value]) -> Vec<&'static str> {
    let mut can = Vec::new();
    for t in traits.iter().filter_map(Value::as_str) {
        let what = match t.rsplit('.').next().unwrap_or(t).to_ascii_lowercase().as_str() {
            "onoff" => "on_off",
            "brightness" => "brightness",
            "colorsetting" => "color_temperature",
            "volume" => "volume",
            "lockunlock" => "lock",
            "temperaturesetting" | "temperaturecontrol" => "thermostat",
            "transportcontrol" | "mediastate" => "media",
            _ => continue,
        };
        if !can.contains(&what) {
            can.push(what);
        }
    }
    can
}

/// `action.devices.types.LIGHT` → `light`.
fn short_type(t: &str) -> String {
    t.rsplit('.').next().unwrap_or(t).to_ascii_lowercase()
}

fn parse_graph(v: &Value) -> HomeGraph {
    let mut homes = Vec::new();
    let mut devices = Vec::new();
    for home in list(at(v, 1)) {
        let Some(home_id) = s(home, 0) else { continue };
        homes.push(Home { id: home_id.to_owned(), name: s(home, 1).unwrap_or_default().to_owned() });
        let mut rooms: Vec<(&str, &str)> = Vec::new();
        for room in list(at(home, 5)) {
            let name = s(room, 2).unwrap_or_default();
            for member in list(at(room, 4)) {
                if let Some(id) = s(at(member, 0), 0) {
                    rooms.push((id, name));
                }
            }
        }
        for rec in list(at(home, 6)) {
            let key = at(rec, 0);
            let Some(id) = s(key, 0) else { continue };
            let agent = at(key, 1);
            let hardware = s(rec, 5).unwrap_or_default();
            let kind = s(at(rec, 20), 0).filter(|t| !t.trim().is_empty()).unwrap_or(hardware);
            devices.push(Device {
                id: id.to_owned(),
                name: s(rec, 3).unwrap_or_default().to_owned(),
                kind: short_type(kind),
                room: rooms.iter().find(|(d, _)| *d == id).map(|(_, r)| (*r).to_owned()),
                can: capabilities(list(at(rec, 6))),
                key: match (s(agent, 0), s(agent, 1)) {
                    (Some(a), Some(p)) => Some((a.to_owned(), p.to_owned())),
                    _ => None,
                },
            });
        }
    }
    HomeGraph { homes, devices }
}

fn parse_states(v: &Value) -> Vec<State> {
    let mut out = Vec::new();
    for result in list(at(v, 0)) {
        let Some(id) = s(at(result, 0), 0) else { continue };
        let mut st = State { id: id.to_owned(), ..State::default() };
        for t in list(at(result, 1)) {
            let f = at(t, 1);
            match s(t, 0) {
                Some("deviceStatus") => st.online = field_bool(f, "online").unwrap_or(false),
                Some("onOff") => st.on = field_bool(f, "onOff"),
                Some("brightness") => st.brightness = field_num(f, "brightness"),
                Some("color") => st.color_temperature_k = field_num(f, "colorTemperature"),
                Some("volume") => {
                    st.volume = field_num(f, "currentVolume");
                    st.muted = field_bool(f, "isMuted");
                }
                Some("lockUnlock") => st.locked = field_bool(f, "isLocked"),
                Some("temperatureSetting") => {
                    st.thermostat_mode = field_str(f, "mode");
                    st.setpoint_c = field_num(f, "thermostatTemperatureSetpointC");
                    st.ambient_c = field_num(f, "ambientAirTemperatureC");
                    st.unit = field_str(at(at(t, 2), 0), "temperatureUnit");
                }
                _ => {}
            }
        }
        out.push(st);
    }
    out
}

impl Client {
    pub fn new(secret: Secret) -> Client {
        Client { secret, http: reqwest::Client::new() }
    }

    pub async fn home_graph(&self) -> Result<HomeGraph, String> {
        Ok(parse_graph(&self.rpc("StructuresService", "GetHomeGraph", json!([])).await?))
    }

    pub async fn states(&self, ids: &[&str]) -> Result<Vec<State>, String> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let body = json!([ids.iter().map(|id| json!([id])).collect::<Vec<_>>()]);
        Ok(parse_states(&self.rpc("HomeControlService", "GetTraits", body).await?))
    }

    /// Sends `change` to `device` and returns its state after, when foyer echoes it.
    pub async fn update(&self, device: &Device, change: &Change) -> Result<Option<State>, String> {
        let (agent, partner) = device.key.as_ref().ok_or_else(|| format!("{} can't be controlled from here.", device.name))?;
        let fields: Vec<Value> = change.fields.iter().map(|(name, v)| json!([name, v])).collect();
        let body = json!([[[[device.id, [agent, partner]], [[change.trait_name, fields]]]]]);
        let reply = self.rpc("HomeControlService", "UpdateTraits", body).await?;
        let challenge = list(at(&reply, 0))
            .iter()
            .flat_map(|r| list(at(r, 1)))
            .filter(|t| s(t, 0) == Some("deviceStatus"))
            .find_map(|t| field_str(at(t, 1), "challenge"));
        match challenge.as_deref() {
            Some("pinNeeded") => return Err(format!("{} needs its PIN: ask the person for it and send it as pin.", device.name)),
            Some("pinIncorrect" | "challengeFailedPinNeeded") => return Err(format!("That PIN didn't open {}.", device.name)),
            Some(c) => return Err(format!("{} asked for a confirmation Shhh doesn't give ({c}).", device.name)),
            None => {}
        }
        Ok(parse_states(&reply).into_iter().find(|st| st.id == device.id))
    }

    pub async fn routines(&self, home: &str) -> Result<Vec<Routine>, String> {
        let reply = self.rpc("AutomationService", "ListAutomations", json!([home])).await?;
        Ok(list(at(&reply, 0))
            .iter()
            .filter_map(|r| {
                Some(Routine { id: s(r, 0)?.to_owned(), name: s(r, 3)?.to_owned(), on_demand: at(r, 2).as_u64() == Some(1) })
            })
            .collect())
    }

    pub async fn run_routine(&self, home: &str, routine: &Routine) -> Result<bool, String> {
        let reply = self.rpc("AutomationService", "ExecuteAutomation", json!([home, routine.id, null, 2])).await?;
        Ok(matches!(at(&reply, 0), Value::String(s) if s == "1") || at(&reply, 0).as_u64() == Some(1))
    }

    /// One call. When foyer turns the cached bearer away, it's sent once more on a fresh one.
    async fn rpc(&self, service: &str, method: &str, body: Value) -> Result<Value, String> {
        let url = format!("{BASE}{service}/{method}");
        let body = body.to_string();
        let mut res = self.post(&url, &body).await?;
        if matches!(res.status().as_u16(), 401 | 403) {
            auth::forget_bearer();
            res = self.post(&url, &body).await?;
        }
        let status = res.status();
        let text = res.text().await.map_err(|e| format!("Couldn't read Google Home's answer: {e}"))?;
        if !status.is_success() {
            tracing::warn!(service, method, status = status.as_u16(), "google home call refused");
            return Err(format!("Google Home refused {method} (HTTP {status})."));
        }
        // Some clients6 answers start with an anti-XSSI line.
        let json = text.trim_start().strip_prefix(")]}'").unwrap_or(&text);
        serde_json::from_str(json).map_err(|_| format!("Google Home's answer to {method} wasn't readable."))
    }

    async fn post(&self, url: &str, body: &str) -> Result<reqwest::Response, String> {
        let bearer = auth::bearer(&self.secret).await?;
        self.http
            .post(url)
            .bearer_auth(&*bearer)
            .header("Content-Type", "application/json+protobuf")
            .header("X-User-Agent", "grpc-web-javascript/0.1")
            .body(body.to_owned())
            .send()
            .await
            .map_err(|e| format!("Couldn't reach Google Home: {e}"))
    }
}
