wit_bindgen::generate!({ path: "wit", world: "connector" });

use serde_json::{Value, json};
use sprite::host::items::Item;
use sprite::host::log::Level;
use sprite::host::{connection, files, http, items, log, secrets, state};
use wit_bindgen::{StreamResult, StreamWriter};

use crate::doorbell::{self, KEEP_RINGS, RING, Ring, SAME_VISITOR_SECS, Watch};
use crate::house;
use crate::socket::{self, Incoming, Said};
use crate::{AREAS, areas, asks, base, entity, origin, outcome, service, status};

struct Connector;

export!(Connector);

/// How many of Home Assistant's heartbeats, one about every minute, pass
/// before the list of doorbells is made anew.
const BEATS: u32 = 60;

fn token() -> Result<String, String> {
    let token = secrets::get("token").unwrap_or_default().trim().to_string();
    if token.is_empty() {
        Err("the access token is not set".into())
    } else {
        Ok(token)
    }
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

const NO_TOKEN: &str = "Home Assistant did not accept the access token; make a new one under your profile, Security";

/// One request to the person's Home Assistant, with their token.
async fn fetch(method: &str, path: &str, body: Option<Value>) -> Result<http::Response, String> {
    let base = base(&secrets::get("address").unwrap_or_default())?;
    http::fetch(http::Request {
        method: method.into(),
        url: format!("{base}{path}"),
        headers: vec![
            ("authorization".into(), format!("Bearer {}", token()?)),
            ("content-type".into(), "application/json".into()),
        ],
        body: body.map(|b| b.to_string().into_bytes()),
    })
    .await
    .map_err(|e| format!("Home Assistant could not be reached at {base}: {e}"))
}

async fn ask(method: &str, path: &str, body: Option<Value>) -> Result<Vec<u8>, String> {
    let answer = fetch(method, path, body).await?;
    match answer.status {
        200 | 201 => Ok(answer.body),
        401 | 403 => Err(NO_TOKEN.into()),
        404 => Err("Home Assistant does not know that thing".into()),
        400 => Err(format!(
            "Home Assistant refused that: {}",
            String::from_utf8_lossy(&answer.body).chars().take(200).collect::<String>()
        )),
        other => Err(format!("Home Assistant answered {other}")),
    }
}

async fn states() -> Result<Value, String> {
    serde_json::from_slice(&ask("GET", "/api/states", None).await?).map_err(|_| "Home Assistant's answer could not be read".to_string())
}

/// What Home Assistant makes of a template.
async fn template(text: String) -> Result<String, String> {
    let said = ask("POST", "/api/template", Some(json!({ "template": text }))).await?;
    Ok(String::from_utf8_lossy(&said).into_owned())
}

/// Keep a ring, unless it is known or the same visitor ringing again.
async fn keep(ring: Ring) -> Result<(), String> {
    let door = format!("rang:{}", ring.fields["door"].as_str().unwrap_or(""));
    let before: u64 = state::get(&door).and_then(|t| t.parse().ok()).unwrap_or(0);
    if ring.at <= before {
        return Ok(());
    }
    if ring.at < before + SAME_VISITOR_SECS {
        state::set(&door, &ring.at.to_string());
        return Ok(());
    }
    let id = ring.id.clone();
    items::put(
        RING.into(),
        vec![Item {
            id: ring.id,
            at: ring.at,
            text: ring.title.clone(),
            title: ring.title,
            json: ring.fields.to_string(),
        }],
    )
    .await?;
    state::set(&door, &ring.at.to_string());
    // Only the latest rings stay on the box.
    let mut ids: Vec<String> = state::get("rings").and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    ids.push(id);
    let ids = ids.split_off(ids.len().saturating_sub(KEEP_RINGS));
    state::set("rings", &json!(ids).to_string());
    items::keep(RING.into(), ids).await
}

/// Look the house over, if it is time or something says it cannot wait,
/// and keep what is to be told as one item.
async fn look_over(hurry: bool) -> Result<(), String> {
    let at = now();
    let before = state::get("looked_at").and_then(|t| t.parse::<u64>().ok()).unwrap_or(0);
    if !hurry && at < before + house::EVERY_SECS {
        return Ok(());
    }
    let faults = house::faults(&states().await?);
    let mut seen = state::get("house").and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let tell = house::look(&mut seen, &faults, at);
    if !tell.is_empty() {
        let (title, text) = house::words(&tell);
        let urgent = if tell[0].urgent { "yes" } else { "no" };
        let id = format!("{at}");
        items::put(
            house::ALERT.into(),
            vec![Item {
                id: id.clone(),
                at,
                title,
                json: json!({ "about": text, "urgent": urgent }).to_string(),
                text,
            }],
        )
        .await?;
        let mut ids: Vec<String> = state::get("alerts").and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        ids.push(id);
        let ids = ids.split_off(ids.len().saturating_sub(house::KEEP_ALERTS));
        state::set("alerts", &json!(ids).to_string());
        items::keep(house::ALERT.into(), ids).await?;
    }
    // Written down last: what could not be kept is told at the next look.
    state::set("house", &json!(seen).to_string());
    state::set("looked_at", &at.to_string());
    Ok(())
}

const CLOSED: &str = "Home Assistant closed the live connection";

async fn send(tx: &mut StreamWriter<u8>, bytes: Vec<u8>) -> Result<(), String> {
    if tx.write_all(bytes).await.is_empty() { Ok(()) } else { Err(CLOSED.into()) }
}

/// Follow the doorbells and the alarms for about an hour: keep each ring
/// as it comes, and look the house over now and then.
async fn listen(things: Vec<String>) -> Result<(), String> {
    let (secure, host, port) = origin(&base(&secrets::get("address").unwrap_or_default())?)?;
    let (mut tx, rx) = wit_stream::new();
    let opened = if secure {
        connection::open(host.clone(), port, rx).await
    } else {
        connection::open_home(host.clone(), port, rx).await
    };
    let mut from = opened.map_err(|e| format!("Home Assistant's live connection could not be made: {e}"))?;
    send(&mut tx, socket::hello(&host, port).into_bytes()).await?;
    let (mut incoming, mut watch, mut beats) = (Incoming::default(), Watch::default(), 0);
    loop {
        while let Some(said) = incoming.said()? {
            let text = match said {
                Said::Close => return Err(CLOSED.into()),
                Said::Ping(body) => {
                    send(&mut tx, socket::pong(&body)).await?;
                    beats += 1;
                    if beats >= BEATS {
                        return Ok(());
                    }
                    look_over(false).await?;
                    continue;
                }
                Said::Text(text) => text,
            };
            let message: Value = serde_json::from_str(&text).map_err(|_| "Home Assistant's live connection could not be read".to_string())?;
            match message["type"].as_str() {
                Some("auth_required") => send(&mut tx, socket::text(&json!({ "type": "auth", "access_token": token()? }).to_string())).await?,
                Some("auth_invalid") => return Err(NO_TOKEN.into()),
                Some("auth_ok") => {
                    let follow = json!({ "id": 1, "type": "subscribe_entities", "entity_ids": things });
                    send(&mut tx, socket::text(&follow.to_string())).await?;
                }
                Some("result") if message["success"] == false => {
                    let why = message["error"]["message"].as_str().unwrap_or("");
                    return Err(format!("Home Assistant would not say when something happens: {why}"));
                }
                Some("result") => log::write(Level::Debug, &format!("listening to {} doorbell(s) and alarm(s)", things.len())),
                Some("event") => {
                    for ring in watch.event(&message["event"]) {
                        keep(ring).await?;
                    }
                    // A leak or smoke does not wait for the next look.
                    if message["event"].to_string().contains("\"binary_sensor.") {
                        look_over(true).await?;
                    }
                }
                _ => {}
            }
        }
        let (result, chunk) = from.read(Vec::with_capacity(16 << 10)).await;
        incoming.add(&chunk);
        if chunk.is_empty() && matches!(result, StreamResult::Dropped) {
            return Err(CLOSED.into());
        }
    }
}

/// The picture of a ring, if the doorbell took one and it is there yet.
async fn door_picture(input: &Value) -> Result<Value, String> {
    let none = |why: &str| Ok(json!({ "picture": "", "why": why }));
    let (_, id) = entity(input["door"].as_str().unwrap_or(""))?;
    let event = input["event"].as_str().unwrap_or("");
    if event.is_empty() {
        return none("this doorbell gives no pictures this way");
    }
    let device = template(format!("{{{{ device_id('{id}') or '' }}}}")).await?;
    let path = doorbell::picture_path(device.trim(), event)?;
    // Small and quick first: for a doorbell that films it is a short
    // moving picture. One that takes photos has a larger one.
    let small = fetch("GET", &format!("{path}/thumbnail"), None).await?;
    let mut body = match small.status {
        200 => small.body,
        401 | 403 => return Err(NO_TOKEN.into()),
        _ => return none("the picture is not there, or not yet"),
    };
    if doorbell::picture_name(&body) == Some("front-door.jpg") {
        let large = fetch("GET", &path, None).await?;
        if large.status == 200 && doorbell::picture_name(&large.body).is_some() {
            body = large.body;
        }
    }
    let Some(name) = doorbell::picture_name(&body) else {
        return none("what the doorbell gave is not a picture");
    };
    let kept = files::put(name.into(), body).await?;
    Ok(json!({ "picture": kept.id }))
}

impl Guest for Connector {
    /// Listen for the doorbells and the alarms, and look the house over.
    /// The box starts this again a minute after it ends.
    async fn run() -> Result<(), String> {
        look_over(false).await?;
        // A home with nothing to listen to is asked about it once an hour.
        let asked = state::get("nothing_at").and_then(|t| t.parse::<u64>().ok()).unwrap_or(0);
        if now() < asked + 3600 {
            return Ok(());
        }
        let states = states().await?;
        let mut things = doorbell::doorbells(&states);
        things.extend(house::alarms(&states));
        if things.is_empty() {
            state::set("nothing_at", &now().to_string());
            log::write(Level::Debug, "no doorbell and no alarm in Home Assistant");
            return Ok(());
        }
        listen(things).await
    }

    async fn act(name: String, input: String) -> Result<String, String> {
        let input: Value = if input.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(&input).map_err(|_| "the request is not JSON".to_string())?
        };
        match name.as_str() {
            // That the address and the token are right.
            "check" => {
                ask("GET", "/api/", None).await?;
                Ok("{}".into())
            }
            "status" => {
                let states = states().await?;
                // Rooms are a nicety: without them the things are still listed.
                let rooms = match ask("POST", "/api/template", Some(json!({ "template": AREAS }))).await {
                    Ok(text) => areas(&String::from_utf8_lossy(&text)),
                    Err(_) => Default::default(),
                };
                Ok(status(&states, &rooms, &input).to_string())
            }
            // Whether anyone was at the door lately.
            "door" => {
                let hours = input["hours"].as_f64().unwrap_or(3.0).clamp(0.1, 48.0);
                let states = states().await?;
                let devices = doorbell::devices(&template(doorbell::DEVICES.into()).await?);
                Ok(doorbell::lately(&states, &devices, hours, now()).to_string())
            }
            "door_picture" => Ok(door_picture(&input).await?.to_string()),
            // Whether this one waits for the person's yes: the box asks before `control`.
            "control.ask" => {
                let (kind, id) = entity(input["entity"].as_str().unwrap_or(""))?;
                let action = input["action"].as_str().unwrap_or("").to_string();
                // Refused here if it makes no sense, before anyone is asked.
                service(&kind, &action, &input["value"])?;
                // Its name says more than its id; without it the id has to do.
                let name = match ask("GET", &format!("/api/states/{id}"), None).await {
                    Ok(body) => serde_json::from_slice::<Value>(&body)
                        .ok()
                        .and_then(|s| s["attributes"]["friendly_name"].as_str().map(str::to_string)),
                    Err(_) => None,
                }
                .unwrap_or_else(|| id.clone());
                Ok(json!({ "ask": asks(&id, &name, &action), "why": format!("{action}: {name}") }).to_string())
            }
            "control" => {
                let (kind, id) = entity(input["entity"].as_str().unwrap_or(""))?;
                let action = input["action"].as_str().unwrap_or("").to_string();
                let (domain, name, mut data) = service(&kind, &action, &input["value"])?;
                data["entity_id"] = json!(id);
                let changed: Value = serde_json::from_slice(&ask("POST", &format!("/api/services/{domain}/{name}"), Some(data)).await?).unwrap_or(Value::Null);
                Ok(outcome(&changed, &id, &action).to_string())
            }
            other => Err(format!("Home Assistant has no action called {other}")),
        }
    }
}
