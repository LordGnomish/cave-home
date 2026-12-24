// SPDX-License-Identifier: Apache-2.0
//! The way to an `OpenGarage`: two questions over HTTP.

use super::GarageConfig;
use crate::http::{self, NoAnswer};
use reqwest::{Client, RequestBuilder};
use serde_json::Value;
use std::fmt;
use std::time::Duration;

/// The longest answer. A usual one has some hundred bytes.
const MOST: usize = 64 * 1024;

/// The key of the device. Nobody reads it where it is printed.
#[derive(Clone, PartialEq, Eq)]
pub struct Key(String);

impl Key {
    /// `None` if it is empty.
    #[must_use]
    pub fn new(text: &str) -> Option<Self> {
        (!text.is_empty()).then(|| Self(text.to_owned()))
    }
}

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Key(..)")
    }
}

/// Why the device has not done what it was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failed {
    Silence(String),
    /// Somebody answers who is no `OpenGarage`.
    Strange,
    /// It says no, with this number.
    Refused(i64),
}

/// What the door is to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    Open,
    Close,
}

pub struct Line {
    http: Client,
    base: String,
    key: Key,
    within: Duration,
}

impl Line {
    pub fn new(config: &GarageConfig) -> Result<Self, String> {
        // A connection for each question: on one that the device has given up
        // in the meantime, nobody would know whether an order has arrived.
        let http = http::client(config.pace.answer)
            .pool_max_idle_per_host(0)
            .build();
        Ok(Self {
            http: http.map_err(|error| error.without_url().to_string())?,
            base: format!("http://{}:{}", config.host, config.port),
            key: config.key.clone(),
            within: config.pace.answer,
        })
    }

    /// How everything is. It needs no key.
    pub async fn state(&self) -> Result<Value, Failed> {
        self.exchange(self.http.get(self.url("jc"))).await
    }

    /// Have the door do `order`, which goes `in_body` if the device knows that,
    /// and in the address if it does not.
    pub async fn give(&self, order: Order, in_body: bool) -> Result<(), Failed> {
        let word = match order {
            Order::Open => "open",
            Order::Close => "close",
        };
        let fields = [("dkey", self.key.0.as_str()), (word, "1")];
        let url = self.url("cc");
        let question = if in_body {
            self.http.post(url).form(&fields)
        } else {
            self.http.get(url).query(&fields)
        };
        let said = self.exchange(question).await?;
        match said["result"].as_i64() {
            Some(1) => Ok(()),
            Some(number) => Err(Failed::Refused(number)),
            None => Err(Failed::Strange),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}/{path}", self.base)
    }

    async fn exchange(&self, question: RequestBuilder) -> Result<Value, Failed> {
        let answer = http::ask(question, self.within, MOST).await;
        let answer = answer.map_err(|why| match why {
            NoAnswer::Silence(why) => Failed::Silence(why),
            NoAnswer::TooLong => Failed::Strange,
        })?;
        let said: Option<Value> = serde_json::from_slice(&answer.body).ok();
        let said = said.filter(|said| answer.status == 200 && said.is_object());
        said.ok_or(Failed::Strange)
    }
}
