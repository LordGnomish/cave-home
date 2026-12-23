// SPDX-License-Identifier: Apache-2.0
//! A controller on 127.0.0.1 with two stations, a rain sensor and a soil sensor.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

/// Its password, and what it is sent for that.
pub const PASSWORD: &str = "rain in may";
const SIGN_IN: &str = "pw=d5021314807b2bad04b40da131d23856";

struct Garden {
    settings: Value,
    /// Every question without the password.
    asked: Vec<String>,
}

pub struct Controller {
    pub port: u16,
    garden: Arc<Mutex<Garden>>,
}

impl Controller {
    /// It serves until the test is over.
    pub fn new() -> std::io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        let garden = Arc::new(Mutex::new(Garden {
            settings: json!({
                "devt": 1_797_000_000, "nbrd": 1, "en": 1, "sn1": 0, "sn2": 1, "rd": 0,
                "rdst": 0, "mac": "00:00:5E:00:53:01", "sbits": [0, 0],
                "ps": [[0, 0, 0, 0], [0, 0, 0, 0]], "lrun": [0, 0, 0, 0], "pq": 0,
                "dname": "Garden",
            }),
            asked: Vec::new(),
        }));
        let served = garden.clone();
        thread::spawn(move || {
            for stream in listener.incoming().map_while(Result::ok) {
                // The other side may have gone.
                let _ = talk(stream, &served);
            }
        });
        Ok(Self { port, garden })
    }

    pub fn asked(&self, path: &str) -> Vec<String> {
        let mut asked = match self.garden.lock() {
            Ok(garden) => garden.asked.clone(),
            Err(broken) => broken.into_inner().asked.clone(),
        };
        asked.retain(|one| one.starts_with(path));
        asked
    }

    /// Whether the sensor `name` is active from now on.
    pub fn is(&self, name: &str, active: bool) {
        let garden = self.garden.lock();
        garden.unwrap_or_else(PoisonError::into_inner).settings[name] = json!(u8::from(active));
    }
}

fn talk(mut stream: TcpStream, garden: &Mutex<Garden>) -> std::io::Result<()> {
    let mut lines = BufReader::new(stream.try_clone()?).lines();
    let first = lines.next().transpose()?.unwrap_or_default();
    while lines
        .next()
        .transpose()?
        .is_some_and(|line| !line.is_empty())
    {}
    let target = first.split(' ').nth(1).unwrap_or_default();
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let fields: Vec<&str> = query.split('&').collect();
    let answer = if fields.contains(&SIGN_IN) {
        let fields: Vec<&str> = fields.into_iter().filter(|one| *one != SIGN_IN).collect();
        garden
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .answer(path, &fields)
    } else {
        json!({ "result": 2 })
    };
    let head = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n";
    stream.write_all(format!("{head}{answer}").as_bytes())
}

impl Garden {
    fn answer(&mut self, path: &str, fields: &[&str]) -> Value {
        self.asked.push(format!("{path}?{}", fields.join("&")));
        match path {
            "/jo" => json!({
                "fwv": 220, "fwm": 1, "hwv": 32, "mas": 0, "sn1t": 1, "sn2t": 3, "wl": 100,
            }),
            "/jn" => json!({ "snames": ["S01", "Beds"], "stn_dis": [0] }),
            "/jp" => json!({ "pd": [[1, 127, 0, [360, 0, 0, 0], [600, 0], "Morning"]] }),
            "/jc" => self.settings.clone(),
            // Only the first station is asked for here.
            "/cm" => {
                let is_open = fields.contains(&"en=1");
                self.settings["sbits"][0] = json!(u8::from(is_open));
                let run = if is_open {
                    [99, 900, 1_797_000_000, 0]
                } else {
                    [0; 4]
                };
                self.settings["ps"][0] = json!(run);
                json!({ "result": 1 })
            }
            _ => json!({ "result": 32 }),
        }
    }
}
