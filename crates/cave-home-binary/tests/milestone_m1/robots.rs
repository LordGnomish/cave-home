// SPDX-License-Identifier: Apache-2.0
//! A robot vacuum with Valetudo in the program: it stands in
//! `configuration.yaml` with its address, and a rule sends it off. What else
//! such a robot does is tested in cave-home-vacuum.

use crate::program::{Program, says};
use crate::scratch::Scratch;
use crate::support::{TestError, TestResult, within};
use std::fs;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::task::JoinSet;

/// `robbie` and `opensesame`, as they are sent.
const PASSWORD: &str = "authorization: Basic cm9iYmllOm9wZW5zZXNhbWU=";

const RULES: &str = "\
- alias: Clean after breakfast
  triggers:
    - trigger: state
      entity_id: vacuum.robbie
      to: docked
  actions:
    - action: vacuum.start
      target:
        entity_id: vacuum.robbie
";

/// What the robot answers. It can start and stop, and is on its dock.
fn answer(path: &str) -> Option<&'static str> {
    Some(match path {
        "valetudo" => r#"{"systemId": "QuietRedOtter"}"#,
        "valetudo/config/customizations" => r#"{"friendlyName": "Robbie"}"#,
        "robot" => r#"{"manufacturer": "Example", "modelName": "X1"}"#,
        "robot/capabilities" => r#"["BasicControlCapability"]"#,
        "robot/state/attributes" => {
            r#"[{"__class": "StatusStateAttribute", "value": "docked", "flag": "none"}]"#
        }
        _ => return None,
    })
}

/// Take one request, and tell `orders` if it is one.
async fn serve(mut stream: TcpStream, orders: UnboundedSender<String>) -> std::io::Result<()> {
    let mut request = Vec::new();
    let is_whole = |request: &[u8]| {
        let text = String::from_utf8_lossy(request);
        // The body of an order is one object.
        text.split_once("\r\n\r\n")
            .is_some_and(|(head, body)| head.starts_with("GET") || body.ends_with('}'))
    };
    while !is_whole(&request) {
        if stream.read_buf(&mut request).await? == 0 {
            return Ok(());
        }
    }
    let request = String::from_utf8_lossy(&request).into_owned();
    let path = request.split(' ').nth(1).unwrap_or_default();
    let path = path.trim_start_matches("/api/v2/");
    let head = |status: &str| {
        format!("HTTP/1.1 {status}\r\nX-Valetudo-Version: 1\r\nConnection: close\r\n")
    };
    let text = if !request.contains(PASSWORD) {
        format!("{}Content-Length: 0\r\n\r\n", head("401 Unauthorized"))
    } else if path.ends_with("/sse") {
        let events = "Content-Type: text/event-stream\r\n\r\n: sse-keep-alive\n";
        let text = format!("{}{events}", head("200 OK"));
        stream.write_all(text.as_bytes()).await?;
        while stream.read(&mut [0; 64]).await? > 0 {}
        return Ok(());
    } else if request.starts_with("PUT") {
        let body = request.lines().last().unwrap_or_default();
        let _ = orders.send(format!("{path} {body}"));
        format!("{}Content-Length: 0\r\n\r\n", head("200 OK"))
    } else {
        let (status, body) = answer(path).map_or(("404 Not Found", ""), |body| ("200 OK", body));
        let length = body.len();
        format!("{}Content-Length: {length}\r\n\r\n{body}", head(status))
    };
    stream.write_all(text.as_bytes()).await
}

#[tokio::test]
async fn a_robot_vacuum_in_the_configuration() -> TestResult {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let (sender, mut orders) = unbounded_channel();
    let robot = tokio::spawn(async move {
        let mut open = JoinSet::new();
        while let Ok((stream, _)) = listener.accept().await {
            open.spawn(serve(stream, sender.clone()));
        }
    });
    let folder = Scratch::new()?;
    let settings = format!(
        "valetudo:\n  robots:\n    - host: 127.0.0.1:{port}\n      username: robbie\n      \
         password: !secret robot\n"
    );
    for (name, text) in [
        ("configuration.yaml", &*settings),
        ("secrets.yaml", "robot: opensesame\n"),
        ("automations.yaml", RULES),
    ] {
        fs::write(folder.path().join(name), text)?;
    }
    let home = Program::run(folder.path(), &[]).await?;
    let order = within("an order", orders.recv()).await?;
    let expected = "robot/capabilities/BasicControlCapability {\"action\":\"start\"}";
    assert_eq!(order.as_deref(), Some(expected));
    let printed = home.stop().await?;
    let shown = printed.join("\n");
    for word in ["opensesame", "Valetudo", "cave_home_vacuum", "error"] {
        assert!(!shown.contains(word), "{word}: {shown}");
    }
    let place = folder.path().to_str().ok_or("no text")?;
    let devices = says(&["devices", "--data-dir", place])?;
    assert!(devices.contains("vacuum.robbie"), "{devices}");
    robot.abort();
    Ok::<(), TestError>(())
}

/// Its address is that of something else. The log says what to do, and the rest
/// of the home is there.
#[tokio::test]
async fn an_address_without_a_robot_vacuum() -> TestResult {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    drop(listener);
    let folder = Scratch::new()?;
    let settings = format!("valetudo: {{robots: [{{host: \"127.0.0.1:{port}\"}}]}}\n");
    fs::write(folder.path().join("configuration.yaml"), settings)?;
    let mut home = Program::run(folder.path(), &[]).await?;
    if home.said("Your robot vacuum does not answer").is_err() {
        home.wait_for("Your robot vacuum does not answer").await?;
    }
    home.stop().await?;
    Ok(())
}
