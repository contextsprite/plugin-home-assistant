//! The web socket Home Assistant speaks (RFC 6455), as much of it as a
//! client that sends a little and listens needs. No input or output here:
//! bytes go in, messages come out.

/// The most one message may be, in bytes.
const MOST: usize = 4 << 20;

#[derive(Debug, PartialEq)]
pub enum Said {
    Text(String),
    Ping(Vec<u8>),
    Close,
}

/// The request that turns the connection into a web socket.
pub fn hello(host: &str, port: u16) -> String {
    // The key only has to be sixteen bytes: it proves the other side
    // speaks the protocol and protects nothing.
    format!(
        "GET /api/websocket HTTP/1.1\r\nHost: {host}:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: c3ByaXRlLWNvbm5lY3Rvcg==\r\nSec-WebSocket-Version: 13\r\n\r\n"
    )
}

/// One frame from us. A client's frames are masked; the mask hides
/// nothing, it only keeps old proxies from misreading them.
pub fn frame(op: u8, body: &[u8]) -> Vec<u8> {
    let mask = [0x5a, 0x1c, 0x93, 0x27];
    let mut out = vec![0x80 | op];
    match body.len() {
        n if n < 126 => out.push(0x80 | n as u8),
        n if n <= u16::MAX as usize => {
            out.push(0x80 | 126);
            out.extend((n as u16).to_be_bytes());
        }
        n => {
            out.push(0x80 | 127);
            out.extend((n as u64).to_be_bytes());
        }
    }
    out.extend(mask);
    out.extend(body.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    out
}

pub fn text(body: &str) -> Vec<u8> {
    frame(1, body.as_bytes())
}

pub fn pong(body: &[u8]) -> Vec<u8> {
    frame(10, body)
}

/// What arrived and was not read yet.
#[derive(Default)]
pub struct Incoming {
    buf: Vec<u8>,
    open: bool,
    /// The parts so far of a message sent in parts.
    parts: Vec<u8>,
}

impl Incoming {
    pub fn add(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// The next thing said, if all of it is here.
    pub fn said(&mut self) -> Result<Option<Said>, String> {
        if !self.open {
            let Some(end) = self.buf.windows(4).position(|w| w == b"\r\n\r\n") else {
                return if self.buf.len() > 16 << 10 {
                    Err("Home Assistant did not open its live connection".into())
                } else {
                    Ok(None)
                };
            };
            let head = String::from_utf8_lossy(&self.buf[..end]).into_owned();
            if head.split_whitespace().nth(1) != Some("101") {
                let said = head.lines().next().unwrap_or("").chars().take(80).collect::<String>();
                return Err(format!("Home Assistant did not open its live connection: {said}"));
            }
            self.buf.drain(..end + 4);
            self.open = true;
        }
        loop {
            let b = &self.buf;
            if b.len() < 2 {
                return Ok(None);
            }
            let (last, op) = (b[0] & 0x80 != 0, b[0] & 0x0f);
            if b[1] & 0x80 != 0 {
                return Err("Home Assistant's live connection could not be read".into());
            }
            let (size, at) = match b[1] & 0x7f {
                126 if b.len() < 4 => return Ok(None),
                126 => (u16::from_be_bytes([b[2], b[3]]) as u64, 4),
                127 if b.len() < 10 => return Ok(None),
                127 => (u64::from_be_bytes(b[2..10].try_into().unwrap_or_default()), 10),
                n => (n as u64, 2),
            };
            if size > MOST as u64 || self.parts.len() as u64 + size > MOST as u64 {
                return Err("Home Assistant sent more at once than this plugin takes".into());
            }
            let end = at + size as usize;
            if b.len() < end {
                return Ok(None);
            }
            let body = b[at..end].to_vec();
            self.buf.drain(..end);
            match op {
                0..=2 => {
                    self.parts.extend(body);
                    if last {
                        let whole = std::mem::take(&mut self.parts);
                        return Ok(Some(Said::Text(String::from_utf8_lossy(&whole).into_owned())));
                    }
                }
                8 => return Ok(Some(Said::Close)),
                9 => return Ok(Some(Said::Ping(body))),
                _ => {}
            }
        }
    }
}
