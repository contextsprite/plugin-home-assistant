//! Rings and doors, from messages shaped as Home Assistant sends them.

use serde_json::{Value, json};
use sprite_connector_home_assistant::doorbell::*;
use sprite_connector_home_assistant::origin;
use sprite_connector_home_assistant::socket::*;

const BELL: &str = "event.front_door_chime";
const CAMERA: &str = "event.front_door_motion";
const RANG_AT: &str = "2030-01-04T10:42:11.123+00:00";

fn at(text: &str) -> u64 {
    moment(text).unwrap()
}

fn first(state: &str) -> Value {
    json!({ "a": { BELL: { "s": state, "c": "x", "lc": 1.5, "a": {
        "event_types": ["ring"], "event_type": "ring", "nest_event_id": "first", "device_class": "doorbell", "friendly_name": "front door Chime" } } } })
}

fn states(bell: &str, camera: &str, camera_saw: &str) -> Value {
    json!([
        { "entity_id": BELL, "state": bell, "attributes": { "device_class": "doorbell", "event_type": "ring", "friendly_name": "Front door Chime" } },
        { "entity_id": CAMERA, "state": camera, "attributes": { "device_class": "motion", "event_type": camera_saw, "friendly_name": "Front door Motion" } },
        // Another camera's events say nothing about the door.
        { "entity_id": "event.garden_motion", "state": "2030-01-04T12:59:00.000+00:00", "attributes": { "device_class": "motion", "event_type": "camera_person" } },
        { "entity_id": "light.kitchen", "state": "on", "attributes": {} }
    ])
}

fn door(bell: &str, camera: &str, saw: &str) -> Value {
    let of = devices(&format!("{BELL}\tdev1\n{CAMERA}\tdev1\nevent.garden_motion\tdev2\n"));
    lately(&states(bell, camera, saw), &of, 3.0, at("2030-01-04T13:00:00+00:00"))
}

#[test]
fn moments_are_read_and_written() {
    assert_eq!(moment("1970-01-01T00:00:00+00:00"), Some(0));
    assert_eq!(moment("2024-02-29T12:00:00.5+00:00"), Some(1_709_208_000));
    assert_eq!(moment("2030-01-04T11:42:11+01:00"), moment(RANG_AT));
    assert_eq!(moment("2030-01-04T05:12:11-05:30"), moment(RANG_AT));
    assert_eq!(iso(at(RANG_AT)), "2030-01-04T10:42:11+00:00");
    assert_eq!(iso(1_709_208_000), "2024-02-29T12:00:00+00:00");
    for not in ["unknown", "unavailable", "", "on", "2030-01-04"] {
        assert_eq!(moment(not), None, "{not}");
    }
}

#[test]
fn a_ring_is_seen_at_first_and_when_it_changes() {
    let mut watch = Watch::default();
    // What was rung last, before this connection was there.
    let rings = watch.event(&first(RANG_AT));
    assert_eq!(rings.len(), 1);
    assert_eq!((rings[0].title.as_str(), rings[0].at), ("Someone rang: Front door", at(RANG_AT)));
    assert_eq!(rings[0].fields, json!({ "door": BELL, "name": "Front door", "event": "first" }));
    // The next ring: only what changed is said.
    let next = json!({ "c": { BELL: { "+": { "s": "2030-01-04T15:00:00.000+00:00", "lc": 2.5, "a": { "nest_event_id": "second" } } } } });
    let rings = watch.event(&next);
    assert_eq!((rings.len(), rings[0].fields["event"].as_str()), (1, Some("second")));
    assert_ne!(rings[0].id, format!("{BELL}/{}", at(RANG_AT)));
    // Its connection to Google comes and goes: nobody rang.
    for state in ["unavailable", "unknown"] {
        assert!(watch.event(&json!({ "c": { BELL: { "+": { "s": state } } } })).is_empty());
    }
    // Something else about it changed: nobody rang.
    assert!(
        watch
            .event(&json!({ "c": { BELL: { "+": { "a": { "friendly_name": "Door Chime" } } } } }))
            .is_empty()
    );
    // A doorbell that is gone, or was never given, is no trouble.
    assert!(watch.event(&json!({ "r": [BELL] })).is_empty());
    assert!(watch.event(&next).is_empty());
}

#[test]
fn a_ring_loses_its_picture_when_home_assistant_takes_it_away() {
    let mut watch = Watch::default();
    watch.event(&first(RANG_AT));
    let rings = watch.event(&json!({ "c": { BELL: { "+": { "s": "2030-01-04T15:00:00+00:00" }, "-": { "a": ["nest_event_id"] } } } }));
    assert_eq!(rings[0].fields, json!({ "door": BELL, "name": "Front door" }));
}

#[test]
fn only_doorbells_are_listened_to() {
    assert_eq!(doorbells(&states(RANG_AT, RANG_AT, "camera_person")), [BELL]);
    assert!(doorbells(&json!([{ "entity_id": "binary_sensor.front", "state": "on", "attributes": { "device_class": "doorbell" } }])).is_empty());
    assert_eq!(door_name("", "event.back_gate_doorbell"), "Back gate");
    assert_eq!(door_name("Doorbell", BELL), "Doorbell");
}

#[test]
fn nobody_came_is_said_only_when_the_door_can_tell() {
    let morning = "2030-01-04T08:00:00+00:00";
    let quiet = door(morning, morning, "camera_motion");
    assert_eq!(
        (quiet["knows"].as_str(), quiet["quiet"].as_str(), quiet["door"].as_str()),
        (Some("yes"), Some("yes"), Some("Front door"))
    );
    // Seen but not rung, and rung.
    let seen = door(morning, "2030-01-04T11:10:00+00:00", "camera_person");
    assert_eq!((seen["quiet"].as_str(), seen["last"].as_str()), (Some("no"), Some("someone was seen")));
    let rang = door("2030-01-04T11:10:00+00:00", morning, "camera_person");
    assert_eq!((rang["quiet"].as_str(), rang["last"].as_str()), (Some("no"), Some("someone rang")));
    // Movement may have been someone: nobody came is not said.
    assert_eq!(door(morning, "2030-01-04T11:10:00+00:00", "camera_motion")["quiet"], "no");
    // Out of reach, silent for days, or never heard: it cannot tell.
    for (bell, camera) in [
        ("unavailable", morning),
        (morning, "unavailable"),
        ("2029-12-20T08:00:00+00:00", "unknown"),
        ("unknown", "unknown"),
    ] {
        assert_eq!(door(bell, camera, "camera_person")["knows"], "no", "{bell} {camera}");
    }
    // A bell without a camera does not see who does not ring.
    let bell_only = json!([{ "entity_id": BELL, "state": morning, "attributes": { "device_class": "doorbell" } }]);
    assert_eq!(lately(&bell_only, &Default::default(), 3.0, at("2030-01-04T13:00:00+00:00"))["knows"], "no");
    assert_eq!(lately(&json!([]), &Default::default(), 3.0, 0)["knows"], "no");
}

#[test]
fn a_picture_is_asked_for_by_names_home_assistant_gives() {
    assert_eq!(picture_path("abc123", "WyJ4Il0=").unwrap(), "/api/nest/event_media/abc123/WyJ4Il0=");
    assert_eq!(picture_path("abc", "Wy/+").unwrap(), "/api/nest/event_media/abc/Wy%2F%2B");
    for (device, event) in [("", "a"), ("a", ""), ("../x", "a"), ("a", "b/../../states"), ("a", "b?c")] {
        assert!(picture_path(device, event).is_err(), "{device} {event}");
    }
    assert_eq!(picture_name(b"GIF89a.."), Some("front-door.gif"));
    assert_eq!(picture_name(&[0xff, 0xd8, 0xff, 0xe0]), Some("front-door.jpg"));
    assert_eq!(picture_name(b"{\"message\":\"no\"}"), None);
}

#[test]
fn an_address_says_where_to_connect() {
    assert_eq!(origin("http://192.168.1.20:8123").unwrap(), (false, "192.168.1.20".into(), 8123));
    assert_eq!(origin("https://home.example.org/ha").unwrap(), (true, "home.example.org".into(), 443));
    assert_eq!(origin("http://home.example.org").unwrap(), (false, "home.example.org".into(), 80));
    assert!(origin("http://").is_err() && origin("nothing").is_err());
}

fn from_server(op: u8, last: bool, body: &[u8]) -> Vec<u8> {
    let mut out = vec![op | if last { 0x80 } else { 0 }];
    match body.len() {
        n if n < 126 => out.push(n as u8),
        n if n < 65_536 => {
            out.push(126);
            out.extend((n as u16).to_be_bytes());
        }
        n => {
            out.push(127);
            out.extend((n as u64).to_be_bytes());
        }
    }
    out.extend(body);
    out
}

#[test]
fn what_is_said_is_read_however_it_is_cut_up() {
    let long = "x".repeat(70_000);
    let mut wire = b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\r\n".to_vec();
    wire.extend(from_server(1, true, b"{}"));
    wire.extend(from_server(9, true, b"beat"));
    wire.extend(from_server(1, false, b"one "));
    // A heartbeat may come between two parts of a message.
    wire.extend(from_server(9, true, b""));
    wire.extend(from_server(0, true, b"two"));
    wire.extend(from_server(1, true, "y".repeat(300).as_bytes()));
    wire.extend(from_server(1, true, long.as_bytes()));
    wire.extend(from_server(8, true, &[3, 232]));
    let want = [
        Said::Text("{}".into()),
        Said::Ping(b"beat".to_vec()),
        Said::Ping(vec![]),
        Said::Text("one two".into()),
        Said::Text("y".repeat(300)),
        Said::Text(long),
        Said::Close,
    ];
    for size in [1, 7, 1000, wire.len()] {
        let (mut incoming, mut got) = (Incoming::default(), Vec::new());
        for piece in wire.chunks(size) {
            incoming.add(piece);
            while let Some(said) = incoming.said().unwrap() {
                got.push(said);
            }
        }
        assert!(got == want, "in pieces of {size}");
    }
}

#[test]
fn a_connection_that_is_not_opened_or_says_too_much_is_given_up() {
    let mut refused = Incoming::default();
    refused.add(b"HTTP/1.1 404 Not Found\r\n\r\n");
    assert!(refused.said().unwrap_err().contains("404"));
    let mut huge = Incoming::default();
    huge.add(b"HTTP/1.1 101 Switching Protocols\r\n\r\n");
    huge.add(&[0x81, 127, 0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]);
    assert!(huge.said().is_err());
}

#[test]
fn what_we_send_is_masked() {
    let sent = text("hello");
    assert_eq!((sent[0], sent[1]), (0x81, 0x85));
    let plain: Vec<u8> = sent[6..].iter().enumerate().map(|(i, b)| b ^ sent[2 + i % 4]).collect();
    assert_eq!(plain, b"hello");
    assert_eq!(text(&"a".repeat(200))[1..4], [0xfe, 0, 200]);
}
