// SPDX-License-Identifier: AGPL-3.0-only
//! Stands between one device and a real relay: it loses an answer, holds a request at an exact
//! moment, or delivers one after its sender gave up. Until the apps can follow a key change it also sends the headers they lack.

use std::io::{copy, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Where a request stops.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum At {
    /// The relay hasn't seen it yet.
    Request,
    /// The relay has answered, and the device hasn't got the answer.
    Answer,
}

enum Then {
    /// The connection ends there.
    Lose,
    /// The connection ends there a moment later, and the request is kept.
    Keep(Sender<Vec<u8>>),
    /// Say that it is there, then wait to go on.
    Hold(Sender<()>, Receiver<()>),
}

struct Stop {
    /// The start of the request line, such as `POST /sync/push`.
    request: String,
    at: At,
    then: Then,
}

#[derive(Default)]
struct Rules {
    headers: Vec<(String, String)>,
    /// Each is used once.
    stops: Vec<Stop>,
    away: bool,
}

pub struct Proxy {
    pub url: String,
    relay: String,
    rules: Arc<Mutex<Rules>>,
}

/// A request that is held. It goes on when this is dropped.
pub struct Held {
    there: Receiver<()>,
    _go_on: Sender<()>,
}

/// A request whose sender got no answer, and which the relay hasn't seen.
pub struct Late {
    relay: String,
    kept: Receiver<Vec<u8>>,
}

impl Late {
    /// Send it to the relay now. Returns the status of the answer, which nobody else gets.
    pub fn deliver(self) -> Result<u16, String> {
        let request = self.kept.try_recv().map_err(|_| "no such request yet")?;
        let send = || -> std::io::Result<String> {
            let mut relay = TcpStream::connect(&self.relay)?;
            relay.write_all(&request)?;
            let mut answer = Vec::new();
            relay.read_to_end(&mut answer)?;
            Ok(String::from_utf8_lossy(&answer).into_owned())
        };
        let answer = send().map_err(|e| e.to_string())?;
        let status = answer.split(' ').nth(1).and_then(|s| s.parse().ok());
        status.ok_or_else(|| "the relay's answer has no status".to_string())
    }
}

impl Held {
    /// Wait until the request is there.
    pub fn wait(&self, patience: Duration) -> Result<(), String> {
        self.there
            .recv_timeout(patience)
            .map_err(|_| format!("no such request within {patience:?}"))
    }
}

impl Proxy {
    /// `relay` is `http://localhost:<port>`.
    pub fn start(relay: &str) -> Result<Self, String> {
        let relay = relay
            .trim_end_matches('/')
            .strip_prefix("http://")
            .ok_or("the relay address must start with http://")?
            .to_string();
        let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let rules = Arc::<Mutex<Rules>>::default();
        let shared = rules.clone();
        let to = relay.clone();
        std::thread::spawn(move || {
            for client in listener.incoming().flatten() {
                let (relay, rules) = (to.clone(), shared.clone());
                // A connection that breaks is the device's to report.
                std::thread::spawn(move || forward(client, &relay, &rules));
            }
        });
        Ok(Self {
            url: format!("http://localhost:{port}"),
            relay,
            rules,
        })
    }

    fn rules(&self) -> std::sync::MutexGuard<'_, Rules> {
        self.rules.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Every later request has this header, instead of its own if it has one.
    pub fn set_header(&self, name: &str, value: &str) {
        let mut rules = self.rules();
        rules.headers.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
        rules.headers.push((name.into(), value.into()));
    }

    /// Send `name` as the client says it again.
    pub fn clear_header(&self, name: &str) {
        let mut rules = self.rules();
        rules.headers.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
    }

    /// While `away`, no request reaches the relay.
    pub fn set_away(&self, away: bool) {
        self.rules().away = away;
    }

    /// Lose the next such request, or its answer.
    pub fn lose(&self, request: &str, at: At) {
        self.rules().stops.push(Stop {
            request: request.into(),
            at,
            then: Then::Lose,
        });
    }

    /// Lose the next such request, and keep it to deliver late.
    pub fn delay(&self, request: &str) -> Late {
        let (keep, kept) = channel();
        self.rules().stops.push(Stop {
            request: request.into(),
            at: At::Request,
            then: Then::Keep(keep),
        });
        Late {
            relay: self.relay.clone(),
            kept,
        }
    }

    /// Hold the next such request, or its answer.
    pub fn hold(&self, request: &str, at: At) -> Held {
        let (arrived, there) = channel();
        let (go_on, wait) = channel();
        self.rules().stops.push(Stop {
            request: request.into(),
            at,
            then: Then::Hold(arrived, wait),
        });
        Held {
            there,
            _go_on: go_on,
        }
    }
}

/// Whether `request` goes on.
fn passes(rules: &Mutex<Rules>, line: &str, at: At, request: &[u8]) -> bool {
    let mut held = rules.lock().unwrap_or_else(|e| e.into_inner());
    if held.away && at == At::Request {
        return false;
    }
    let found = held
        .stops
        .iter()
        .position(|s| s.at == at && line.starts_with(&s.request));
    let Some(stop) = found.map(|i| held.stops.remove(i)) else {
        return true;
    };
    drop(held);
    match stop.then {
        Then::Lose => false,
        Then::Keep(keep) => {
            let _ = keep.send(request.to_vec());
            // Whole seconds are signed, so what the sender signs next isn't the same again.
            std::thread::sleep(Duration::from_millis(1100));
            false
        }
        Then::Hold(arrived, go_on) => {
            let _ = arrived.send(());
            // The other end never sends: it ends.
            let _ = go_on.recv();
            true
        }
    }
}

/// One request for each connection, so that only the first head has to be read.
fn forward(mut client: TcpStream, relay: &str, rules: &Mutex<Rules>) -> std::io::Result<()> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        client.read_exact(&mut byte)?;
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let mut lines = head.trim_end().split("\r\n");
    let line = lines.next().unwrap_or_default().to_string();
    let mut headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(name, value)| (name.to_string(), value.trim().to_string()))
        .collect();
    let mut set = rules
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .headers
        .clone();
    set.push(("connection".into(), "close".into()));
    headers.retain(|(name, _)| !set.iter().any(|(n, _)| n.eq_ignore_ascii_case(name)));
    let length: u64 = headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.parse().ok())
        .unwrap_or(0);
    let mut request = line.clone() + "\r\n";
    for (name, value) in headers.iter().chain(&set) {
        request += &format!("{name}: {value}\r\n");
    }
    request += "\r\n";
    let mut request = request.into_bytes();
    (&client).take(length).read_to_end(&mut request)?;

    if !passes(rules, &line, At::Request, &request) {
        return client.shutdown(Shutdown::Both);
    }
    let mut upstream = TcpStream::connect(relay)?;
    upstream.write_all(&request)?;
    let mut first = [0];
    upstream.read_exact(&mut first)?;
    if !passes(rules, &line, At::Answer, &request) {
        return client.shutdown(Shutdown::Both);
    }
    client.write_all(&first)?;
    copy(&mut upstream, &mut client)?;
    client.shutdown(Shutdown::Both)
}
