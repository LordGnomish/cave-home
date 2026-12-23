// SPDX-License-Identifier: Apache-2.0
//! One question to a device, and answers of every kind.

use cave_home_energy::Address;
use cave_home_energy::http::{Login, NoAnswer, Question, ask};
use cave_home_energy::testing::{Device, Reply, TestResult};
use std::time::Duration;

const LONG: Duration = Duration::from_secs(30);

fn question(path: &str) -> Question {
    Question {
        path: path.to_owned(),
        limit: 100,
        ..Question::default()
    }
}

#[tokio::test]
async fn a_device_is_asked_and_answers() -> TestResult {
    let device = Device::plug_in(|asked| {
        let of_length = |length| Reply::With(200, "x".repeat(length));
        match asked.what.as_str() {
            "GET /100" => of_length(100),
            "GET /101" => of_length(101),
            "GET /401" => Reply::With(401, String::new()),
            "GET /400" => Reply::With(400, String::new()),
            "GET /500" => Reply::With(500, String::new()),
            "GET /302" => Reply::With(302, String::new()),
            "GET /words" => Reply::Bytes(b"good morning\r\n\r\n".to_vec()),
            "GET /half" => {
                Reply::Bytes(b"HTTP/1.1 200 x\r\nContent-Length: 50\r\n\r\nhalf".to_vec())
            }
            "GET /head" => {
                let head = format!("HTTP/1.1 200 x\r\nA: {}\r\n\r\n", "a".repeat(100_000));
                Reply::Bytes(head.into_bytes())
            }
            "GET /gone" => Reply::Bytes(Vec::new()),
            "POST /order" => Reply::With(200, "done".to_owned()),
            _ => Reply::Silence,
        }
    })
    .await?;
    let address = Address::read(&device.address.to_string(), 80)?;
    let answer = ask(&address, question("/100"), LONG).await;
    assert_eq!(answer.map(|answer| answer.len()), Ok(100));
    for (path, why) in [
        ("/101", NoAnswer::Strange),
        ("/401", NoAnswer::Locked),
        ("/400", NoAnswer::Refused),
        ("/500", NoAnswer::Strange),
        ("/302", NoAnswer::Strange),
        ("/words", NoAnswer::Strange),
        ("/half", NoAnswer::Strange),
        ("/head", NoAnswer::Strange),
        ("/gone", NoAnswer::Silence),
    ] {
        let answer = ask(&address, question(path), LONG).await;
        assert_eq!(answer, Err(why), "{path}");
    }
    let short = Duration::from_millis(50);
    let answer = ask(&address, question("/silent"), short).await;
    assert_eq!(answer, Err(NoAnswer::Silence));

    let login = Login {
        name: "admin".to_owned(),
        password: "a:b".to_owned(),
    };
    let shown = format!("{login:?}");
    assert!(shown.contains("admin") && !shown.contains("a:b"), "{shown}");
    let order = Question {
        is_order: true,
        form: "data={}".to_owned(),
        login: Some(login),
        ..question("/order")
    };
    let answer = ask(&address, order, LONG).await;
    assert_eq!(answer.as_deref(), Ok(b"done".as_slice()));
    let orders = device.orders();
    assert_eq!(orders[0].body, "data={}");
    let form = Some("application/x-www-form-urlencoded");
    assert_eq!(orders[0].header("content-type"), form);
    let questions = device.asked();
    assert_eq!(questions[0].header("content-type"), None);
    assert_eq!(
        orders[0].header("authorization"),
        Some("Basic YWRtaW46YTpi")
    );
    Ok(())
}

#[tokio::test]
async fn nobody_is_there() -> TestResult {
    let mut device = Device::plug_in(|_| Reply::Silence).await?;
    device.unplug().await;
    let address = Address::read(&device.address.to_string(), 80)?;
    let answer = ask(&address, question("/"), LONG).await;
    assert_eq!(answer, Err(NoAnswer::Silence));
    Ok(())
}
