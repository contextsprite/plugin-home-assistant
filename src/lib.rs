//! Home Assistant, read and steered through its own web service. This
//! part is plain Rust: what to keep of what Home Assistant says, and
//! which of its services an action means.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

pub mod doorbell;
pub mod house;
pub mod socket;

#[cfg(target_arch = "wasm32")]
mod plugin;

/// The kinds of thing that are passed on. Where people and devices are
/// is not among them.
const KINDS: [&str; 25] = [
    "light",
    "switch",
    "fan",
    "climate",
    "cover",
    "lock",
    "vacuum",
    "media_player",
    "sensor",
    "binary_sensor",
    "humidifier",
    "water_heater",
    "alarm_control_panel",
    "scene",
    "script",
    "input_boolean",
    "select",
    "input_select",
    "number",
    "input_number",
    "button",
    "input_button",
    "valve",
    "weather",
    "update",
];

/// What is passed on about a thing besides its state. Everything else,
/// such as positions and pictures, is dropped.
const KEEP: [&str; 23] = [
    "unit_of_measurement",
    "device_class",
    "current_temperature",
    "temperature",
    "target_temp_low",
    "target_temp_high",
    "hvac_action",
    "preset_mode",
    "current_humidity",
    "fan_mode",
    "current_position",
    "battery_level",
    "media_title",
    "media_artist",
    "source",
    "is_volume_muted",
    "options",
    "min",
    "max",
    "step",
    "fan_speed",
    "status",
    "effect",
];

/// Words that mark a thing as saying where someone or something is, or
/// which network it is on: a phone's street address, a car's
/// destination, a Wi-Fi name. Such a thing is not passed on, whatever
/// its kind.
const WHERE: [&str; 14] = [
    "geocoded",
    "location",
    "latitude",
    "longitude",
    "coordinates",
    "gps",
    "destination",
    "distance to",
    "arrival",
    "ssid",
    "ip address",
    "mac address",
    "public ip",
    "wifi connection",
];

/// Whether a thing tells where someone or something is.
pub fn tells_where(id: &str, name: &str) -> bool {
    let text = format!("{id} {name}").to_lowercase().replace(['_', '-'], " ");
    WHERE.iter().any(|w| text.contains(w))
}

/// The most things one answer lists.
const MOST: usize = 60;

/// The address as the person wrote it, as the start of a request.
pub fn base(address: &str) -> Result<String, String> {
    let address = address.trim().trim_end_matches('/');
    if address.is_empty() {
        return Err("Home Assistant's address is not set".into());
    }
    if !(address.starts_with("http://") || address.starts_with("https://")) {
        return Err("write Home Assistant's address with http:// in front, such as http://192.168.1.20:8123".into());
    }
    Ok(address.to_string())
}

/// Where that address leads, for a connection: whether with TLS, the
/// host and the port.
pub fn origin(base: &str) -> Result<(bool, String, u16), String> {
    let bad = || format!("{base} is not an address this plugin can keep a connection to");
    let (scheme, rest) = base.split_once("://").ok_or_else(bad)?;
    let secure = scheme.eq_ignore_ascii_case("https");
    let at = rest.split(['/', '?', '#']).next().unwrap_or("");
    let at = at.rsplit('@').next().unwrap_or(at);
    let (host, port) = match at.rsplit_once(':') {
        Some((host, port)) if !port.ends_with(']') => (host, port.parse().map_err(|_| bad())?),
        _ => (at, if secure { 443 } else { 80 }),
    };
    if host.is_empty() { Err(bad()) } else { Ok((secure, host.to_string(), port)) }
}

/// A thing's id as Home Assistant writes one, such as `light.kitchen`.
pub fn entity(id: &str) -> Result<(String, String), String> {
    let id = id.trim().to_lowercase();
    let ok = |part: &str| !part.is_empty() && part.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    match id.split_once('.') {
        Some((kind, name)) if ok(kind) && ok(name) => Ok((kind.to_string(), id.clone())),
        _ => Err(format!("{id} is not a thing's id; status gives the ids, such as light.kitchen")),
    }
}

/// The template that asks Home Assistant which room each thing is in.
pub const AREAS: &str = "{% for s in states %}{{ s.entity_id }}\t{{ area_name(s.entity_id) or '' }}\n{% endfor %}";

/// What that template gave: a room for each thing that has one.
pub fn areas(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|line| line.split_once('\t'))
        .map(|(id, area)| (id.trim().to_string(), area.trim().to_string()))
        .filter(|(id, area)| !id.is_empty() && !area.is_empty())
        .collect()
}

fn same(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

/// One thing, with what is kept of it.
fn thing(state: &Value, area: Option<&String>) -> Value {
    let id = state["entity_id"].as_str().unwrap_or("");
    let attrs = state["attributes"].as_object().cloned().unwrap_or_default();
    let mut out = Map::new();
    out.insert("id".into(), json!(id));
    out.insert("name".into(), json!(attrs.get("friendly_name").and_then(Value::as_str).unwrap_or(id)));
    out.insert("state".into(), state["state"].clone());
    if let Some(area) = area {
        out.insert("area".into(), json!(area));
    }
    for key in KEEP {
        if let Some(value) = attrs.get(key).filter(|v| !v.is_null()) {
            out.insert(key.into(), value.clone());
        }
    }
    // Brightness as people say it: out of a hundred.
    if let Some(b) = attrs.get("brightness").and_then(Value::as_f64) {
        out.insert("brightness".into(), json!((b / 255.0 * 100.0).round()));
    }
    if let Some(changed) = state["last_changed"].as_str() {
        out.insert("changed".into(), json!(changed.get(..19).unwrap_or(changed)));
    }
    Value::Object(out)
}

/// What the home is doing, from all of Home Assistant's states: the
/// things that fit what was asked, or with nothing asked and a large
/// home, how many there are by room and kind.
pub fn status(states: &Value, areas: &BTreeMap<String, String>, ask: &Value) -> Value {
    let (area, kind, find) = (ask["area"].as_str(), ask["kind"].as_str(), ask["find"].as_str().map(str::to_lowercase));
    let all = ask["all"].as_bool().unwrap_or(false);
    let empty = Vec::new();
    let fits: Vec<&Value> = states
        .as_array()
        .unwrap_or(&empty)
        .iter()
        .filter(|s| {
            let id = s["entity_id"].as_str().unwrap_or("");
            let Some((k, _)) = id.split_once('.') else { return false };
            let name = s["attributes"]["friendly_name"].as_str().unwrap_or("");
            let gone = matches!(s["state"].as_str(), Some("unavailable" | "unknown") | None);
            KINDS.contains(&k)
                && !tells_where(id, name)
                && (all || !gone)
                && kind.is_none_or(|want| same(want, k) || same(want.trim_end_matches('s'), k))
                && area.is_none_or(|want| areas.get(id).is_some_and(|a| same(a, want)))
                && find
                    .as_ref()
                    .is_none_or(|word| id.contains(word.as_str()) || name.to_lowercase().contains(word.as_str()))
        })
        .collect();
    let asked = area.is_some() || kind.is_some() || find.is_some();
    if !asked && fits.len() > MOST {
        let (mut rooms, mut kinds): (BTreeMap<String, u32>, BTreeMap<String, u32>) = Default::default();
        for s in &fits {
            let id = s["entity_id"].as_str().unwrap_or("");
            *rooms.entry(areas.get(id).cloned().unwrap_or("no room".into())).or_default() += 1;
            *kinds.entry(id.split('.').next().unwrap_or("").to_string()).or_default() += 1;
        }
        return json!({ "things": fits.len(), "by_area": rooms, "by_kind": kinds,
                       "note": "Too many to list at once: ask with an area, a kind or a word to see the things themselves." });
    }
    let things: Vec<Value> = fits
        .iter()
        .take(MOST)
        .map(|s| thing(s, areas.get(s["entity_id"].as_str().unwrap_or(""))))
        .collect();
    let mut out = json!({ "things": things });
    if fits.len() > MOST {
        out["more"] = json!(fits.len() - MOST);
        out["note"] = json!("Only the first are listed: narrow it with an area, a kind or a word.");
    }
    if fits.is_empty() {
        out["note"] = json!("Nothing fits that. Ask without a filter to see the rooms and kinds there are.");
    }
    out
}

fn number(action: &str, value: &Value, low: f64, high: f64) -> Result<f64, String> {
    let n = value
        .as_f64()
        .or_else(|| value.as_str().and_then(|s| s.trim().parse().ok()))
        .ok_or(format!("{action} needs a number"))?;
    if !(low..=high).contains(&n) {
        return Err(format!("{action} must be between {low} and {high}"));
    }
    Ok(n)
}

fn words(value: &Value) -> String {
    value
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| if value.is_null() { String::new() } else { value.to_string() })
}

/// The service an action on a kind of thing means: its domain, its
/// name, and what goes with it.
pub fn service(kind: &str, action: &str, value: &Value) -> Result<(String, String, Value), String> {
    const TOGGLES: [&str; 13] = [
        "light",
        "switch",
        "fan",
        "input_boolean",
        "media_player",
        "climate",
        "humidifier",
        "water_heater",
        "remote",
        "siren",
        "automation",
        "script",
        "scene",
    ];
    let action = action.trim().to_lowercase();
    let done = |domain: &str, service: &str, data: Value| Ok((domain.to_string(), service.to_string(), data));
    match (action.as_str(), kind) {
        ("on", "scene" | "script") => done(kind, "turn_on", json!({})),
        ("on" | "off", k) if TOGGLES.contains(&k) => done(kind, &format!("turn_{action}"), json!({})),
        ("toggle", k) if TOGGLES.contains(&k) => done(kind, "toggle", json!({})),
        ("on", "alarm_control_panel") => done(kind, "alarm_arm_away", json!({})),
        ("off" | "disarm", "alarm_control_panel") => done(kind, "alarm_disarm", json!({})),
        ("brightness", "light") => match number(&action, value, 0.0, 100.0)? {
            0.0 => done("light", "turn_off", json!({})),
            n => done("light", "turn_on", json!({ "brightness_pct": n })),
        },
        ("color", "light") => done("light", "turn_on", json!({ "color_name": words(value).to_lowercase() })),
        ("temperature", "climate") => done(kind, "set_temperature", json!({ "temperature": number(&action, value, 5.0, 30.0)? })),
        ("temperature", "water_heater") => done(kind, "set_temperature", json!({ "temperature": number(&action, value, 5.0, 75.0)? })),
        ("mode", "climate") => done(kind, "set_hvac_mode", json!({ "hvac_mode": words(value) })),
        ("mode" | "set", "select" | "input_select") => done(kind, "select_option", json!({ "option": words(value) })),
        ("mode", "fan") => done(kind, "set_preset_mode", json!({ "preset_mode": words(value) })),
        ("set", "number" | "input_number") => done(kind, "set_value", json!({ "value": number(&action, value, -1e9, 1e9)? })),
        ("lock" | "unlock" | "open", "lock") => done(kind, &action, json!({})),
        ("open" | "close" | "stop", "cover" | "valve") => done(kind, &format!("{action}_{kind}"), json!({})),
        ("press", "button" | "input_button") => done(kind, "press", json!({})),
        ("start" | "pause", "vacuum") => done(kind, &action, json!({})),
        ("on", "vacuum") => done(kind, "start", json!({})),
        ("dock" | "off", "vacuum") => done(kind, "return_to_base", json!({})),
        ("play" | "pause", "media_player") => done(kind, &format!("media_{action}"), json!({})),
        ("volume", "media_player") => done(kind, "volume_set", json!({ "volume_level": number(&action, value, 0.0, 100.0)? / 100.0 })),
        _ => Err(format!(
            "a {kind} cannot {action}. Actions: on, off, toggle, brightness, color, temperature, mode, set, lock, unlock, open, close, stop, press, start, pause, dock, play, volume"
        )),
    }
}

/// Whether an action on a thing waits for the person's yes. Everyday
/// things do not. Unlocking, opening and pressing buttons do, and so
/// does anything about an alarm, an oven or hob, a garage door or gate,
/// or a car's guards, unless the action makes it safe.
pub fn asks(id: &str, name: &str, action: &str) -> bool {
    let text = format!("{id} {name}").to_lowercase().replace(['_', '-'], " ");
    let has = |words: &[&str]| words.iter().any(|w| text.contains(w));
    let kind = id.split('.').next().unwrap_or("");
    let action = action.trim().to_lowercase();
    let action = action.as_str();
    // Buttons do who knows what; a few are harmless.
    if kind == "button" || kind == "input_button" || action == "press" {
        return !has(&["flash", "refresh", "update", "identify"]);
    }
    // Arming is fine; anything else to an alarm waits.
    if kind == "alarm_control_panel" {
        return !matches!(action, "on" | "lock");
    }
    if matches!(action, "unlock" | "open" | "disarm") {
        return true;
    }
    // Guards: switching one off lowers protection.
    if has(&["sentry", "alarm", "valet", "child lock"]) {
        return !matches!(action, "on" | "lock" | "close");
    }
    if has(&[
        "oven",
        "hob",
        "cooktop",
        "stove",
        "keyless",
        "homelink",
        "garage",
        "gate",
        "speed limit",
        "pin to drive",
    ]) {
        return !matches!(action, "off" | "close" | "lock" | "stop" | "pause" | "dock");
    }
    false
}

/// What came of an action: the thing's new state if Home Assistant gave it.
pub fn outcome(changed: &Value, id: &str, action: &str) -> Value {
    let now = changed
        .as_array()
        .and_then(|list| list.iter().find(|s| s["entity_id"] == id))
        .map(|s| s["state"].clone());
    match now {
        Some(state) => json!({ "done": true, "entity": id, "action": action, "state": state }),
        None => json!({ "done": true, "entity": id, "action": action, "note": "Home Assistant took it; status shows the new state in a moment." }),
    }
}
