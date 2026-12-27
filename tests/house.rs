//! What seems off in a house, and that each thing is told once.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use sprite_connector_home_assistant::house::*;

fn thing(id: &str, state: &str, class: &str, name: &str) -> Value {
    let unit = match class {
        "battery" => "%",
        "temperature" => "°C",
        _ => "",
    };
    json!({ "entity_id": id, "state": state, "attributes": { "device_class": class, "friendly_name": name, "unit_of_measurement": unit } })
}

fn said(states: Value) -> Vec<String> {
    faults(&states).into_iter().map(|f| f.words).collect()
}

#[test]
fn things_that_seem_off_are_found() {
    assert_eq!(
        said(json!([
            thing("binary_sensor.sink", "on", "moisture", "Under the sink"),
            thing("sensor.freezer", "-4.5", "temperature", "Freezer"),
            thing("sensor.fridge", "14", "temperature", "Koelkast"),
            thing("sensor.lock_battery", "8", "battery", "Lock battery"),
            thing("cover.garage", "open", "garage", "Garage"),
        ])),
        [
            "Under the sink is wet",
            "Freezer is at -4.5°C, warm for a freezer",
            "Koelkast is at 14°C, warm for a fridge",
            "Lock battery is at 8%",
            "Garage has been open for over an hour"
        ]
    );
}

#[test]
fn an_ordinary_house_and_the_people_in_it_give_nothing() {
    let quiet = json!([
        thing("binary_sensor.sink", "off", "moisture", "Under the sink"),
        thing("sensor.freezer", "-19", "temperature", "Freezer"),
        thing("sensor.living", "21", "temperature", "Living room"),
        thing("sensor.lock_battery", "unavailable", "battery", "Lock battery"),
        thing("binary_sensor.hall", "on", "motion", "Hall"),
        thing("binary_sensor.bed", "on", "occupancy", "Bed"),
        thing("binary_sensor.window", "on", "window", "Window"),
        { "entity_id": "person.someone", "state": "not_home", "attributes": {} },
        { "entity_id": "cover.blind", "state": "open", "attributes": { "device_class": "blind" } }
    ]);
    assert!(said(quiet).is_empty());
    // An open window matters when the heating runs.
    let heating = json!([
        thing("binary_sensor.window", "on", "window", "Window"),
        { "entity_id": "climate.living", "state": "heat", "attributes": { "hvac_action": "heating" } }
    ]);
    assert_eq!(said(heating), ["Window is open while the heating is on"]);
}

/// Look every quarter of an hour, `n` times from `from`; how often it was told.
fn looks(seen: &mut BTreeMap<String, Seen>, faults: &[Fault], from: u64, n: u64) -> usize {
    (0..n).map(|i| look(seen, faults, from + i * EVERY_SECS).len()).sum()
}

#[test]
fn each_thing_is_told_once_and_only_when_it_lasts() {
    let (mut seen, start, quarter) = (BTreeMap::new(), 1_000_000, EVERY_SECS);
    let door = faults(&json!([thing("binary_sensor.door", "on", "door", "Back door")]));
    let leak = faults(&json!([thing("binary_sensor.sink", "on", "moisture", "Sink")]));
    let battery = faults(&json!([thing("binary_sensor.lock", "on", "battery", "Lock")]));
    // A leak is told at once; a door only after an hour, and then once.
    assert_eq!(looks(&mut seen, &leak, start, 1), 1);
    assert_eq!(looks(&mut seen, &door, start, 4), 0);
    assert_eq!(looks(&mut seen, &door, start + 4 * quarter, 1), 1);
    assert_eq!(looks(&mut seen, &door, start + 5 * quarter, 20), 0);
    // Closed for a moment and open again is the same time.
    let later = start + 25 * quarter;
    assert_eq!(looks(&mut seen, &[], later, 1) + looks(&mut seen, &door, later + quarter, 8), 0);
    // Left open again the next day, or a second leak: told again.
    let next = start + 100 * quarter;
    assert_eq!(looks(&mut seen, &door, next, 5), 1);
    assert_eq!(looks(&mut seen, &leak, next, 1), 1);
    // A battery that comes and goes is told once in a week.
    assert_eq!(looks(&mut seen, &battery, next, 5), 1);
    assert_eq!(looks(&mut seen, &battery, next + 200 * quarter, 9), 0);
    // Open for two short times is not one long time.
    let mut seen = BTreeMap::new();
    assert_eq!(looks(&mut seen, &door, start, 3) + looks(&mut seen, &door, start + 10 * quarter, 3), 0);
}

#[test]
fn several_at_once_are_one_message_with_the_urgent_first() {
    let all = faults(&json!([
        thing("sensor.a_battery", "3", "battery", "Lock battery"),
        thing("binary_sensor.sink", "on", "moisture", "Sink")
    ]));
    let mut seen = BTreeMap::new();
    look(&mut seen, &all[..1], 1000);
    let mut told = Vec::new();
    for at in [1900, 2800, 3700] {
        told.extend(look(&mut seen, &all[..1], at));
    }
    assert!(told.is_empty());
    let told = look(&mut seen, &all, 4600);
    assert_eq!(
        words(&told),
        ("2 things at home seem off".into(), "Sink is wet.\nLock battery is at 3%.".into())
    );
    assert_eq!(words(&told[..1]), ("Sink is wet".into(), String::new()));
    assert_eq!(
        alarms(&json!([
            thing("binary_sensor.sink", "off", "moisture", "Sink"),
            thing("binary_sensor.door", "on", "door", "Door")
        ])),
        ["binary_sensor.sink"]
    );
}
