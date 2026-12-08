//! States shaped as Home Assistant gives them.

use serde_json::{Value, json};
use sprite_connector_home_assistant::*;

fn home() -> Value {
    json!([
        { "entity_id": "light.kitchen", "state": "on", "last_changed": "2030-01-04T18:02:11.123456+00:00",
          "attributes": { "friendly_name": "Kitchen light", "brightness": 128, "entity_picture": "/local/x.png" } },
        { "entity_id": "climate.living_room", "state": "heat",
          "attributes": { "friendly_name": "Thermostat", "current_temperature": 19.5, "temperature": 20, "latitude": 1.0 } },
        { "entity_id": "device_tracker.phone", "state": "home", "attributes": { "latitude": 52.0, "longitude": 5.0 } },
        { "entity_id": "person.someone", "state": "home", "attributes": { "latitude": 52.0, "longitude": 5.0 } },
        { "entity_id": "sensor.phone_geocoded_location", "state": "1 Example Street, Exampleton", "attributes": { "friendly_name": "Phone Geocoded location" } },
        { "entity_id": "sensor.phone_wifi", "state": "ExampleNet", "attributes": { "friendly_name": "Phone SSID" } },
        { "entity_id": "sensor.car_route", "state": "Exampleton", "attributes": { "friendly_name": "Car Destination" } },
        { "entity_id": "sensor.broken", "state": "unavailable", "attributes": {} },
        { "entity_id": "lock.front_door", "state": "locked", "attributes": { "friendly_name": "Front door" } }
    ])
}

#[test]
fn things_are_listed_with_their_room_and_nothing_about_where_anyone_is() {
    let rooms = areas("light.kitchen\tKitchen\nclimate.living_room\tLiving room\nlock.front_door\t\n\n");
    assert_eq!(rooms.len(), 2);
    let out = status(&home(), &rooms, &json!({}));
    let things = out["things"].as_array().unwrap();
    let ids: Vec<&str> = things.iter().map(|t| t["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["light.kitchen", "climate.living_room", "lock.front_door"]);
    assert_eq!(
        things[0],
        json!({ "id": "light.kitchen", "name": "Kitchen light", "state": "on", "area": "Kitchen", "brightness": 50.0, "changed": "2030-01-04T18:02:11" })
    );
    assert_eq!(
        (things[1]["current_temperature"].as_f64(), things[1]["temperature"].as_i64()),
        (Some(19.5), Some(20))
    );
    let text = out.to_string();
    assert!(
        !text.contains("latitude") && !text.contains("picture") && !text.contains("person") && !text.contains("tracker") && !text.contains("Example"),
        "{text}"
    );
}

#[test]
fn a_room_a_kind_or_a_word_narrows_it() {
    let rooms = areas("light.kitchen\tKitchen\n");
    let ids = |ask: Value| -> Vec<String> {
        status(&home(), &rooms, &ask)["things"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["id"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(ids(json!({ "area": "kitchen" })), ["light.kitchen"]);
    assert_eq!(ids(json!({ "kind": "locks" })), ["lock.front_door"]);
    assert_eq!(ids(json!({ "find": "thermo" })), ["climate.living_room"]);
    assert_eq!(ids(json!({ "kind": "sensor", "all": true })), ["sensor.broken"]);
    assert!(
        status(&home(), &rooms, &json!({ "area": "Attic" }))["note"]
            .as_str()
            .unwrap()
            .starts_with("Nothing fits")
    );
}

#[test]
fn a_large_home_is_counted_first() {
    let many: Vec<Value> = (0..70)
        .map(|i| json!({ "entity_id": format!("light.l{i}"), "state": "off", "attributes": {} }))
        .collect();
    let rooms = areas("light.l0\tHall\n");
    let out = status(&json!(many), &rooms, &json!({}));
    assert_eq!(
        (out["things"].as_u64(), out["by_kind"]["light"].as_u64(), out["by_area"]["Hall"].as_u64()),
        (Some(70), Some(70), Some(1))
    );
    let listed = status(&json!(many), &rooms, &json!({ "kind": "light" }));
    assert_eq!((listed["things"].as_array().unwrap().len(), listed["more"].as_u64()), (60, Some(10)));
}

#[test]
fn actions_become_services() {
    let s = |kind: &str, action: &str, value: Value| service(kind, action, &value).map(|(d, n, data)| format!("{d}.{n} {data}"));
    assert_eq!(s("light", "on", Value::Null).unwrap(), "light.turn_on {}");
    assert_eq!(s("light", "brightness", json!(40)).unwrap(), r#"light.turn_on {"brightness_pct":40.0}"#);
    assert_eq!(s("light", "brightness", json!("0")).unwrap(), "light.turn_off {}");
    assert_eq!(
        s("climate", "temperature", json!(21.5)).unwrap(),
        r#"climate.set_temperature {"temperature":21.5}"#
    );
    assert_eq!(s("cover", "close", Value::Null).unwrap(), "cover.close_cover {}");
    assert_eq!(s("vacuum", "dock", Value::Null).unwrap(), "vacuum.return_to_base {}");
    assert_eq!(
        s("media_player", "volume", json!(30)).unwrap(),
        r#"media_player.volume_set {"volume_level":0.3}"#
    );
    assert!(s("climate", "temperature", json!(45)).unwrap_err().contains("between 5 and 30"));
    assert!(s("sensor", "on", Value::Null).unwrap_err().starts_with("a sensor cannot on"));
}

#[test]
fn ids_and_addresses_are_checked() {
    assert_eq!(entity(" Light.Kitchen ").unwrap(), ("light".to_string(), "light.kitchen".to_string()));
    assert!(entity("light/../x").is_err() && entity("kitchen").is_err());
    assert_eq!(base("http://192.168.1.20:8123/").unwrap(), "http://192.168.1.20:8123");
    assert!(base("192.168.1.20:8123").unwrap_err().contains("http://"));
    assert_eq!(
        outcome(&json!([{ "entity_id": "light.kitchen", "state": "on" }]), "light.kitchen", "on")["state"],
        "on"
    );
}

#[test]
fn everyday_things_happen_and_risky_ones_wait() {
    // Everyday.
    assert!(!asks("light.kitchen", "Kitchen light", "on"));
    assert!(!asks("climate.living_room", "Thermostat", "temperature"));
    assert!(!asks("vacuum.downstairs", "Vacuum", "start"));
    assert!(!asks("cover.bedroom_blinds", "Bedroom blinds", "close"));
    // Unlocking, opening, buttons.
    assert!(asks("lock.front_door", "Front door", "unlock") && !asks("lock.front_door", "Front door", "lock"));
    assert!(asks("cover.bedroom_blinds", "Bedroom blinds", "open"));
    assert!(asks("button.car_honk", "Honk", "press") && !asks("button.car_flash_lights", "Flash lights", "press"));
    // Guards and the risky: making safe is free, the other way waits.
    assert!(asks("switch.car_sentry_mode", "Sentry mode", "off") && !asks("switch.car_sentry_mode", "Sentry mode", "on"));
    assert!(asks("switch.oven", "Oven", "on") && !asks("switch.oven", "Oven", "off"));
    assert!(asks("cover.garage_door", "Garage door", "stop") == false && asks("cover.garage_door", "Garage door", "open"));
    assert!(asks("alarm_control_panel.home", "Home alarm", "off") && !asks("alarm_control_panel.home", "Home alarm", "on"));
}
