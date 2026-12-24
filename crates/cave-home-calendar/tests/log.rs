// SPDX-License-Identifier: Apache-2.0
//! What is in the log about calendars, in a process of its own: whoever listens
//! there hears every home of the process, and every library.

use cave_home_calendar::home::{Address, CalendarConfig, Calendars, CalendarsConfig, Source};
use cave_home_hub::{Home, HomeConfig, TestClock};
use std::fmt::{self, Write as _};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use time::macros::datetime;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Metadata, Subscriber};

type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;

/// Everything that is logged at any level, with every field: by `tracing`, and
/// by `log`, which some libraries use.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<String>>);

impl Log {
    fn text(&self) -> String {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn write(&self, line: &str) {
        let mut log = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        log.push_str(line);
        log.push('\n');
        drop(log);
    }

    /// The lines of the calendars alone.
    fn ours(&self) -> Vec<String> {
        let text = self.text();
        let ours = text
            .lines()
            .filter_map(|line| line.strip_prefix("cave_home_calendar: "));
        ours.map(|line| line.trim_end().to_owned()).collect()
    }
}

struct Fields<'a>(&'a mut String);

impl Visit for Fields<'_> {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        let _ = if field.name() == "message" {
            write!(self.0, "{value:?} ")
        } else {
            write!(self.0, "{field}={value:?} ")
        };
    }
}

impl Subscriber for Log {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }
    fn event(&self, event: &Event<'_>) {
        let mut line = format!("{}: ", event.metadata().target());
        event.record(&mut Fields(&mut line));
        self.write(&line);
    }
    fn new_span(&self, attributes: &Attributes<'_>) -> Id {
        let mut line = String::new();
        attributes.record(&mut Fields(&mut line));
        self.write(&line);
        Id::from_u64(1)
    }
    fn record(&self, _: &Id, values: &Record<'_>) {
        let mut line = String::new();
        values.record(&mut Fields(&mut line));
        self.write(&line);
    }
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
}

impl log::Log for Log {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }
    fn log(&self, record: &log::Record<'_>) {
        self.write(&format!("{}: {}", record.target(), record.args()));
    }
    fn flush(&self) {}
}

async fn until(holds: impl Fn() -> bool + Send + Sync) -> TestResult {
    let step = async {
        while !holds() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    };
    Ok(tokio::time::timeout(Duration::from_secs(60), step).await?)
}

const GOOD: &str = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nSUMMARY:Doctor\nLOCATION:Clinic\n\
                    DTSTART:20270106\nEXDATE:never\nEND:VEVENT\nEND:VCALENDAR\n";

/// A server on this computer that answers with what is given.
async fn serve(given: Arc<Mutex<String>>) -> std::io::Result<(u16, JoinHandle<()>)> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let server = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                let Ok(byte) = stream.read_u8().await else {
                    break;
                };
                head.push(byte);
            }
            let answer = given.lock().unwrap_or_else(PoisonError::into_inner).clone();
            let _ = stream.write_all(answer.as_bytes()).await;
        }
    });
    Ok((port, server))
}

/// The person at the hub hears what is wrong once, in words. The address, the
/// password and what the family does are in no line and in no `{:?}`.
#[tokio::test]
async fn no_line_says_an_address() -> TestResult {
    let log = Log::default();
    tracing::subscriber::set_global_default(log.clone())?;
    log::set_boxed_logger(Box::new(log.clone()))?;
    log::set_max_level(log::LevelFilter::Trace);
    let name = format!("cave-home-calendar-log-{}", std::process::id());
    let data_dir = std::env::temp_dir().join(name);
    let _ = std::fs::remove_dir_all(&data_dir);
    let answer = Arc::new(Mutex::new("HTTP/1.1 500 Oh\r\n\r\n".to_owned()));
    let (port, server) = serve(answer.clone()).await?;

    let hands = TestClock::at(datetime!(2027-01-05 6:00 UTC));
    let config = HomeConfig {
        data_dir: data_dir.clone(),
    };
    let home = Home::prepare(config)?.with_clock(hands.clock()).start();
    let address = format!("http://ayse:geheim@127.0.0.1:{port}/private-12345/bins.ics?key=67890");
    let source = Source::Internet {
        address: Address::new(&address)?,
        every: None,
    };
    let file = CalendarConfig {
        id: "family".to_owned(),
        name: "Family".to_owned(),
        source: Source::File("family.ics".into()),
    };
    let config = CalendarsConfig {
        calendars: vec![
            CalendarConfig {
                id: "bins".to_owned(),
                name: "Bins".to_owned(),
                source,
            },
            file,
        ],
    };
    let calendars = Calendars::start(config.clone(), home.clone()).await?;
    until(|| log.ours().len() == 2).await?;
    let missing = data_dir.join("family.ics").display().to_string();
    let mut ours = log.ours();
    ours.sort();
    assert_eq!(
        ours,
        [
            "the calendar `Bins` cannot be read at the moment: it answers with an error (500) — \
             your home does not know its events yet, and tries again later"
                .to_owned(),
            format!(
                "the calendar `Family` cannot be read: there is no file `{missing}` — look at \
                     the file, and at its name in your settings"
            ),
        ]
    );
    // The second time without an answer is no news, and a good one is.
    tokio::time::sleep(Duration::from_millis(50)).await;
    hands.pass(Duration::from_secs(300));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(log.ours().len(), 2);
    let good = format!(
        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n{GOOD}",
        GOOD.len()
    );
    *answer.lock().unwrap_or_else(PoisonError::into_inner) = good;
    hands.pass(Duration::from_secs(600));
    until(|| log.ours().len() == 4).await?;
    assert_eq!(
        log.ours()[2..],
        [
            "the calendar `Bins`, line 6: `never` is no day and no time, and is left out",
            "the calendar `Bins` can be read again",
        ]
    );
    // The same calendar comes again, with the same line in it.
    hands.pass(Duration::from_secs(3600));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(log.ours().len(), 4);
    server.abort();
    hands.pass(Duration::from_secs(3600));
    until(|| log.ours().len() == 5).await?;
    assert_eq!(
        log.ours()[4],
        "the calendar `Bins` cannot be read at the moment: it cannot be reached — your home goes \
         by what it has read last, and tries again later"
    );
    let shown = format!("{config:?} {calendars:?} {home:?}");
    calendars.stop().await;
    home.stop().await?;
    let text = log.text();
    let _ = std::fs::remove_dir_all(&data_dir);
    for word in [
        "private-12345",
        "67890",
        "geheim",
        "ayse",
        "Doctor",
        "Clinic",
    ] {
        assert!(!shown.contains(word), "{word} in {shown}");
        let line = text.lines().find(|line| line.contains(word));
        assert_eq!(line, None, "{word}");
    }
    Ok(())
}
