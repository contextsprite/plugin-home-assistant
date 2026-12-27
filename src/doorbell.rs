//! Doorbells: who rang and when, from what Home Assistant says of its
//! doorbells as it happens. Only a ring is kept. That someone was seen
//! at a door is looked up when it is asked for, never written down.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};

/// The kind of item a ring is.
pub const RING: &str = "doorbell_ring";
/// Two rings this close together are one visitor.
pub const SAME_VISITOR_SECS: u64 = 60;
/// How many rings are kept for the person to look back on.
pub const KEEP_RINGS: usize = 30;
/// A camera that saw nothing for this long may not be working: then it
/// is not said that nobody came.
const TRUSTED_SECS: u64 = 3 * 86_400;

/// The template that asks which device each of Home Assistant's events is of.
pub const DEVICES: &str = "{% for s in states.event %}{{ s.entity_id }}\t{{ device_id(s.entity_id) or '' }}\n{% endfor %}";

/// A moment as Home Assistant writes one, `2030-01-04T18:02:11.123+00:00`,
/// in seconds since 1970; none for `unknown` and the like.
pub fn moment(text: &str) -> Option<u64> {
    let n = |from: usize, to: usize| text.get(from..to)?.parse::<i64>().ok();
    let b = text.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b' ') || b[13] != b':' {
        return None;
    }
    let (y, m, d) = (n(0, 4)?, n(5, 7)?, n(8, 10)?);
    // Days since 1970 in the Gregorian calendar, with the year starting in March.
    let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let days = 365 * y + y / 4 - y / 100 + y / 400 + (m * 306 + 5) / 10 + d - 1 - 719_468;
    let secs = days * 86_400 + n(11, 13)? * 3600 + n(14, 16)? * 60 + n(17, 19)?;
    // The offset from UTC after the seconds, if it has one.
    let zone = text[19..].trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let ahead = match (zone.get(..1), zone.get(1..3).and_then(|h| h.parse::<i64>().ok())) {
        (Some(sign @ ("+" | "-")), Some(hours)) => {
            let minutes = zone[3..].trim_start_matches(':').parse::<i64>().unwrap_or(0);
            (hours * 3600 + minutes * 60) * if sign == "-" { -1 } else { 1 }
        }
        _ => 0,
    };
    u64::try_from(secs - ahead).ok()
}

/// What an event of Home Assistant's was, by the word it uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Rang,
    Person,
    Movement,
}

fn what(class: &str, event_type: &str) -> What {
    let word = event_type.to_lowercase();
    if word.contains("person") {
        What::Person
    } else if class == "doorbell" && !word.contains("motion") && !word.contains("sound") {
        What::Rang
    } else {
        What::Movement
    }
}

/// The door as a person calls it: "Front door Chime" is "Front door".
pub fn door_name(friendly: &str, id: &str) -> String {
    let bare = id.split_once('.').map_or(id, |(_, n)| n).replace('_', " ");
    let from = if friendly.trim().is_empty() { bare.as_str() } else { friendly.trim() };
    let mut words: Vec<&str> = from.split_whitespace().collect();
    while words.len() > 1 && ["chime", "doorbell", "ring", "motion"].contains(&words[words.len() - 1].to_lowercase().as_str()) {
        words.pop();
    }
    let name = words.join(" ");
    let mut letters = name.chars();
    letters
        .next()
        .map(|c| c.to_uppercase().collect::<String>() + letters.as_str())
        .unwrap_or_default()
}

/// A thing's class, if it is one of Home Assistant's events.
fn class(state: &Value) -> Option<&str> {
    state["entity_id"].as_str()?.strip_prefix("event.")?;
    state["attributes"]["device_class"].as_str()
}

/// The ids of the doorbells among all states.
pub fn doorbells(states: &Value) -> Vec<String> {
    let mut ids: Vec<String> = states
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| class(s) == Some("doorbell"))
        .filter_map(|s| s["entity_id"].as_str().map(str::to_string))
        .collect();
    ids.sort();
    ids
}

/// A ring, ready to be kept.
#[derive(Clone, Debug, PartialEq)]
pub struct Ring {
    pub id: String,
    pub at: u64,
    pub title: String,
    pub fields: Value,
}

/// The doorbells followed over one connection. Home Assistant gives each
/// whole once and then only what changed of it.
#[derive(Default)]
pub struct Watch {
    things: BTreeMap<String, (String, Map<String, Value>)>,
}

impl Watch {
    /// Take in one message about the doorbells; gives the rings in it.
    pub fn event(&mut self, event: &Value) -> Vec<Ring> {
        let mut touched = BTreeSet::new();
        for (id, whole) in event["a"].as_object().into_iter().flatten() {
            let attributes = whole["a"].as_object().cloned().unwrap_or_default();
            self.things.insert(id.clone(), (whole["s"].as_str().unwrap_or("").into(), attributes));
            touched.insert(id.clone());
        }
        for (id, change) in event["c"].as_object().into_iter().flatten() {
            let Some((state, attributes)) = self.things.get_mut(id) else { continue };
            for gone in change["-"]["a"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                attributes.remove(gone);
            }
            attributes.extend(change["+"]["a"].as_object().cloned().unwrap_or_default());
            if let Some(now) = change["+"]["s"].as_str() {
                *state = now.into();
                touched.insert(id.clone());
            }
        }
        for id in event["r"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            self.things.remove(id);
        }
        touched.iter().filter_map(|id| self.ring(id)).collect()
    }

    fn ring(&self, id: &str) -> Option<Ring> {
        let (state, attributes) = self.things.get(id)?;
        // An event's state is the moment it last happened.
        let at = moment(state)?;
        let word = |name: &str| attributes.get(name).and_then(Value::as_str).unwrap_or("");
        if what("doorbell", word("event_type")) != What::Rang {
            return None;
        }
        let name = door_name(word("friendly_name"), id);
        let mut fields = json!({ "door": id, "name": name });
        // What Google knows its picture by, if it is a Nest doorbell.
        if !word("nest_event_id").is_empty() {
            fields["event"] = json!(word("nest_event_id"));
        }
        Some(Ring {
            id: format!("{id}/{at}"),
            at,
            title: format!("Someone rang: {name}"),
            fields,
        })
    }
}

/// The device each event is of, from what `DEVICES` gave.
pub fn devices(text: &str) -> BTreeMap<String, String> {
    crate::areas(text)
}

/// Whether anyone was at a door lately: at each doorbell and at the
/// camera of the same device. `now` in seconds since 1970.
///
/// `knows` is no unless there is a doorbell that also sees, it can be
/// reached, and it saw something in the last days; only then does
/// `quiet` mean anything.
pub fn lately(states: &Value, devices: &BTreeMap<String, String>, hours: f64, now: u64) -> Value {
    let all: Vec<&Value> = states.as_array().into_iter().flatten().collect();
    let bells = doorbells(states);
    let homes: BTreeSet<&String> = bells.iter().filter_map(|id| devices.get(id)).collect();
    // Each door: whether it sees, and the last thing that happened there.
    let (mut sees, mut last) = (false, None::<(u64, What, String)>);
    for s in all {
        let id = s["entity_id"].as_str().unwrap_or("");
        let Some(class) = class(s) else { continue };
        let of_a_door = bells.iter().any(|b| b == id) || devices.get(id).is_some_and(|d| homes.contains(d));
        if !of_a_door {
            continue;
        }
        if s["state"] == "unavailable" {
            return json!({ "knows": "no", "why": "the doorbell cannot be reached" });
        }
        sees |= class == "motion";
        let Some(at) = s["state"].as_str().and_then(moment) else { continue };
        if last.as_ref().is_none_or(|(before, _, _)| at > *before) {
            let word = s["attributes"]["event_type"].as_str().unwrap_or("");
            let name = door_name(s["attributes"]["friendly_name"].as_str().unwrap_or(""), id);
            last = Some((at, what(class, word), name));
        }
    }
    let Some((at, what, name)) = last.filter(|(at, _, _)| sees && at + TRUSTED_SECS > now) else {
        let why = if bells.is_empty() {
            "there is no doorbell in Home Assistant"
        } else {
            "the doorbell has not seen anything lately, so it may not be working"
        };
        return json!({ "knows": "no", "why": why });
    };
    let quiet = at + ((hours * 3600.0) as u64) < now;
    json!({
        "knows": "yes",
        "door": name,
        "quiet": if quiet { "yes" } else { "no" },
        "last_at": iso(at),
        "last": match what { What::Rang => "someone rang", What::Person => "someone was seen", What::Movement => "something moved" },
    })
}

/// Seconds since 1970 as a moment in UTC.
pub fn iso(at: u64) -> String {
    let (days, secs) = ((at / 86_400) as i64 + 719_468, at % 86_400);
    let era = days / 146_097;
    let of_era = days - era * 146_097;
    let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let m = (5 * of_year + 2) / 153;
    let day = of_year - (153 * m + 2) / 5 + 1;
    let month = if m < 10 { m + 3 } else { m - 9 };
    let year = year + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}+00:00",
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}

/// The path of a Nest event's picture; an error when either name is not
/// one Home Assistant gives.
pub fn picture_path(device: &str, event: &str) -> Result<String, String> {
    let ok = |t: &str| !t.is_empty() && t.len() < 2000 && t.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_=+/".contains(&b));
    if !ok(device) || device.contains(['/', '+']) || !ok(event) {
        return Err("that is not an event of a doorbell".into());
    }
    // The event's name is base64: what a path would misread is written out.
    let event = event.replace('+', "%2B").replace('/', "%2F");
    Ok(format!("/api/nest/event_media/{device}/{event}"))
}

/// What a picture's file is called, by how its bytes begin; none when
/// they are not a picture.
pub fn picture_name(body: &[u8]) -> Option<&'static str> {
    if body.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("front-door.jpg")
    } else if body.starts_with(b"\x89PNG") {
        Some("front-door.png")
    } else if body.starts_with(b"GIF8") {
        Some("front-door.gif")
    } else {
        None
    }
}
