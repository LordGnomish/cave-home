// SPDX-License-Identifier: Apache-2.0
//! A home that writes to phones and does nothing else, for trying it out:
//!
//! ```text
//! cargo run -p cave-home-notify --example messages -- <folder> [<address>]
//! ```
//!
//! `notifications.yaml` is in the folder. Each line that is typed then goes to
//! the whole family with a button, and an answer is shown.

use cave_home_hub::{Home, HomeConfig};
use cave_home_notify::{Limits, Notifications, SIGN_IN_FILE, Settings};
use serde_json::json;
use std::error::Error;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, BufReader, stdin};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mut arguments = std::env::args().skip(1);
    let folder = PathBuf::from(arguments.next().ok_or("which folder?")?);
    let address = arguments.next().unwrap_or_else(|| "127.0.0.1:2586".into());
    let settings = Settings::read(&folder)?.ok_or("there is no notifications.yaml in it")?;
    let home = Home::start(HomeConfig {
        data_dir: folder.clone(),
    })?;
    let listener = TcpListener::bind(address).await?;
    println!("phones are answered at {}", listener.local_addr()?);
    println!("sign-ins: {}", folder.join(SIGN_IN_FILE).display());
    let limits = Limits::default();
    let messages = Notifications::start(&home, &folder, settings, listener, limits).await?;
    let show = Arc::new(|event: &cave_home_hub::Event| println!("answer: {}", event.data));
    let _listening = home
        .bus()
        .async_listen_dyn("mobile_app_notification_action", show);
    let mut lines = BufReader::new(stdin()).lines();
    while let Some(line) = lines.next_line().await? {
        let data = json!({
            "message": line,
            "data": { "actions": [{ "action": "SEEN", "title": "I have seen it" }] },
        });
        let services = home.services();
        let sent = services.call("notify", "family", Some(data), None, false);
        if let Err(error) = sent.await {
            println!("{error}");
        }
    }
    messages.stop().await;
    home.stop().await?;
    Ok(())
}
