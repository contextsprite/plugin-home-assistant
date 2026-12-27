//! Whether something in the house seems off, by fixed rules over what
//! Home Assistant says of its things: a leak, a freezer that warms up, a
//! door left open, a battery that runs out. It is about things only.
//! Nothing is said or kept about who is home, asleep or away.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::tells_where;

/// The kind of item that says something seems off.
pub const ALERT: &str = "house_alert";
/// How often the house is looked over.
pub const EVERY_SECS: u64 = 15 * 60;
/// How many alerts are kept to look back on.
pub const KEEP_ALERTS: usize = 30;
const MINUTE: u64 = 60;
const HOUR: u64 = 3600;
const WEEK: u64 = 7 * 24 * HOUR;

/// Something that seems off now.
#[derive(Clone, Debug, PartialEq)]
pub struct Fault {
    /// The thing and what is wrong with it.
    pub key: String,
    pub words: String,
    /// How long it must have been so before it is told.
    pub wait: u64,
    pub urgent: bool,
}

/// What is remembered of a fault between looks.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Seen {
    pub since: u64,
    pub last: u64,
    /// Fine again for this long, it is new when it comes back. A battery
    /// at the edge is told once, not each time it dips; a second leak is
    /// told again.
    pub rest: u64,
    pub told: bool,
}

/// What cannot wait for the next look.
fn danger(class: &str) -> Option<&'static str> {
    Some(match class {
        "moisture" => "is wet",
        "smoke" => "senses smoke",
        "gas" => "senses gas",
        "carbon_monoxide" => "senses carbon monoxide",
        _ => return None,
    })
}

fn class(state: &Value) -> &str {
    state["attributes"]["device_class"].as_str().unwrap_or("")
}

fn id(state: &Value) -> &str {
    state["entity_id"].as_str().unwrap_or("")
}

/// The sensors to hear from the moment they change: leaks, smoke, gas.
pub fn alarms(states: &Value) -> Vec<String> {
    let all = states.as_array().into_iter().flatten();
    let mut ids: Vec<String> = all
        .filter(|s| id(s).starts_with("binary_sensor.") && danger(class(s)).is_some())
        .map(|s| id(s).to_string())
        .collect();
    ids.sort();
    ids
}

/// Everything that seems off, whether or not it was told before.
pub fn faults(states: &Value) -> Vec<Fault> {
    let all: Vec<&Value> = states.as_array().into_iter().flatten().collect();
    let heating = all.iter().any(|s| id(s).starts_with("climate.") && s["attributes"]["hvac_action"] == "heating");
    let mut out = Vec::new();
    for s in all {
        let (id, class, state) = (id(s), class(s), s["state"].as_str().unwrap_or(""));
        let name = s["attributes"]["friendly_name"].as_str().unwrap_or(id).trim();
        if tells_where(id, name) {
            continue;
        }
        let mut add = |what: &str, words: String, wait: u64, urgent: bool| {
            out.push(Fault {
                key: format!("{id}|{what}"),
                words,
                wait,
                urgent,
            })
        };
        match id.split_once('.').map_or("", |(kind, _)| kind) {
            "binary_sensor" if state == "on" => match class {
                "battery" => add("battery", format!("{name} is low"), HOUR, false),
                "door" | "garage_door" => add("open", format!("{name} has been open for over an hour"), HOUR, false),
                "window" if heating => add("open", format!("{name} is open while the heating is on"), HOUR / 2, false),
                _ => {
                    if let Some(what) = danger(class) {
                        add("danger", format!("{name} {what}"), 0, true);
                    }
                }
            },
            "cover" if state == "open" && matches!(class, "garage" | "garage_door") => {
                add("open", format!("{name} has been open for over an hour"), HOUR, false)
            }
            "sensor" => {
                let Ok(n) = state.parse::<f64>() else { continue };
                let unit = s["attributes"]["unit_of_measurement"].as_str().unwrap_or("");
                match class {
                    "battery" if unit == "%" && n <= 10.0 => add("battery", format!("{name} is at {n:.0}%"), HOUR, false),
                    "temperature" => {
                        let celsius = if unit == "°F" { (n - 32.0) / 1.8 } else { n };
                        let words = name.to_lowercase();
                        let is = |list: &[&str]| list.iter().any(|w| words.contains(w));
                        // After the shopping is put away it is warm for a while.
                        if is(&["freezer", "vriezer", "vriesvak"]) {
                            if celsius > -10.0 {
                                add("warm", format!("{name} is at {n}{unit}, warm for a freezer"), 90 * MINUTE, true);
                            }
                        } else if is(&["fridge", "refrigerator", "koelkast"]) && celsius > 10.0 {
                            add("warm", format!("{name} is at {n}{unit}, warm for a fridge"), 90 * MINUTE, true);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    out
}

/// Hold what is off now against what was seen before. Gives what is to be
/// told: off for long enough, and not told yet.
pub fn look(seen: &mut BTreeMap<String, Seen>, faults: &[Fault], now: u64) -> Vec<Fault> {
    seen.retain(|_, s| now < s.last + if s.told { s.rest } else { 2 * EVERY_SECS });
    let mut tell = Vec::new();
    for fault in faults {
        let s = seen.entry(fault.key.clone()).or_insert(Seen {
            since: now,
            rest: if fault.key.ends_with("|battery") { WEEK } else { HOUR },
            ..Default::default()
        });
        s.last = now;
        if !s.told && now >= s.since + fault.wait {
            s.told = true;
            tell.push(fault.clone());
        }
    }
    tell.sort_by_key(|f| !f.urgent);
    tell
}

/// What to call an alert, and what it says: a few in the first, all in the second.
pub fn words(tell: &[Fault]) -> (String, String) {
    let title = match tell {
        [one] => one.words.clone(),
        all => format!("{} things at home seem off", all.len()),
    };
    let text = if tell.len() == 1 {
        String::new()
    } else {
        tell.iter().map(|f| format!("{}.", f.words)).collect::<Vec<_>>().join("\n")
    };
    (title, text)
}
