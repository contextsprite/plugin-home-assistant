wit_bindgen::generate!({ path: "wit", world: "connector" });

use serde_json::{Value, json};
use sprite::host::{http, secrets};

use crate::{AREAS, areas, asks, base, entity, outcome, service, status};

struct Connector;

export!(Connector);

/// One request to the person's Home Assistant, with their token.
async fn ask(method: &str, path: &str, body: Option<Value>) -> Result<Vec<u8>, String> {
    let base = base(&secrets::get("address").unwrap_or_default())?;
    let token = secrets::get("token").filter(|t| !t.trim().is_empty()).ok_or("the access token is not set")?;
    let answer = http::fetch(http::Request {
        method: method.into(),
        url: format!("{base}{path}"),
        headers: vec![
            ("authorization".into(), format!("Bearer {}", token.trim())),
            ("content-type".into(), "application/json".into()),
        ],
        body: body.map(|b| b.to_string().into_bytes()),
    })
    .await
    .map_err(|e| format!("Home Assistant could not be reached at {base}: {e}"))?;
    match answer.status {
        200 | 201 => Ok(answer.body),
        401 | 403 => Err("Home Assistant did not accept the access token; make a new one under your profile, Security".into()),
        404 => Err("Home Assistant does not know that thing".into()),
        400 => Err(format!(
            "Home Assistant refused that: {}",
            String::from_utf8_lossy(&answer.body).chars().take(200).collect::<String>()
        )),
        other => Err(format!("Home Assistant answered {other}")),
    }
}

impl Guest for Connector {
    /// Nothing to bring in: this plugin only answers when asked.
    async fn run() -> Result<(), String> {
        Ok(())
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
                let states: Value =
                    serde_json::from_slice(&ask("GET", "/api/states", None).await?).map_err(|_| "Home Assistant's answer could not be read".to_string())?;
                // Rooms are a nicety: without them the things are still listed.
                let rooms = match ask("POST", "/api/template", Some(json!({ "template": AREAS }))).await {
                    Ok(text) => areas(&String::from_utf8_lossy(&text)),
                    Err(_) => Default::default(),
                };
                Ok(status(&states, &rooms, &input).to_string())
            }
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
