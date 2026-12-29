// SPDX-License-Identifier: Apache-2.0
//! The program itself with an inverter, a meter and a wallbox, from
//! `configuration.yaml` to a car that is charged with what the sun has to spare.
//! The devices are the test. What the home knows is read from what its rules
//! order at the wallbox.

mod address;
mod scratch;

use address::own_address;
use cave_home_energy::testing::{Device, Reply, TestError, TestResult};
use parking_lot::Mutex;
use scratch::Scratch;
use serde_json::{Value, json};
use std::fs::File;
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::path::Path;
use std::process::{Child, Command};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// Upper bound for any single step. No test expects anything to happen quickly.
const WAIT: Duration = Duration::from_secs(90);

/// Wait until `look` finds something.
async fn until<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> Result<T, TestError> {
    let begun = Instant::now();
    loop {
        if let Some(found) = look() {
            return Ok(found);
        }
        if begun.elapsed() > WAIT {
            return Err(format!("{what} did not come").into());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

// ---- an inverter with a meter ------------------------------------------------------------

/// Where the registers begin.
const BASE: usize = 40_000;

type Registers = Arc<Mutex<Vec<u16>>>;

fn text(text: &str, registers: usize) -> Vec<u16> {
    let mut bytes = text.as_bytes().to_vec();
    bytes.resize(registers * 2, 0);
    let words = bytes.chunks_exact(2);
    words
        .map(|bytes| u16::from_be_bytes([bytes[0], bytes[1]]))
        .collect()
}

fn who(model: &str, serial: &str) -> Vec<u16> {
    let mut values = vec![1, 66];
    values.extend(text("Sunmaker", 16));
    values.extend(text(model, 16));
    values.extend(text("", 16));
    values.extend(text(serial, 16));
    values.extend([1, 0x8000]);
    values
}

/// The roof gives `power` and has made `energy` Wh in all, and `spare` goes to
/// the grid.
fn roof(power: u16, energy: u16, spare: u16) -> Vec<u16> {
    let mut all = text("SunS", 2);
    all.extend(who("Roof", "R-1"));
    // Model 103: the power at 12, the energy at 22, the state at 36.
    let mut inverter = vec![0xFFFF; 50];
    for (at, value) in [
        (12, power),
        (13, 0),
        (22, 0),
        (23, energy),
        (24, 0),
        (36, 4),
    ] {
        inverter[at] = value;
    }
    inverter[38..40].fill(0);
    all.extend([103, 50]);
    all.extend(inverter);
    all.extend(who("Meter", "M-1"));
    // Model 203: the power at 16, what was given at 36, what was taken at 44.
    let mut meter = vec![0xFFFF; 105];
    let given = 0_u16.wrapping_sub(spare);
    for (at, value) in [
        (16, given),
        (20, 0),
        (36, 0),
        (37, 9000),
        (44, 0),
        (45, 7000),
        (52, 0),
    ] {
        meter[at] = value;
    }
    meter[103..105].fill(0);
    all.extend([203, 105]);
    all.extend(meter);
    all.extend([0xFFFF, 0]);
    all
}

/// Has the inverter answer, and returns where.
async fn inverter(registers: Registers) -> Result<SocketAddr, TestError> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(answer(stream, registers.clone()));
        }
    });
    Ok(address)
}

/// Answers every question for registers (function 3).
async fn answer(mut stream: TcpStream, registers: Registers) -> Option<()> {
    loop {
        let mut question = [0; 12];
        stream.read_exact(&mut question).await.ok()?;
        let first = usize::from(u16::from_be_bytes([question[8], question[9]]));
        let count = usize::from(u16::from_be_bytes([question[10], question[11]]));
        let values = first.checked_sub(BASE).and_then(|first| {
            let registers = registers.lock();
            Some(registers.get(first..first + count)?.to_vec())
        });
        let answer = values.map_or_else(
            || vec![question[7] | 0x80, 2],
            |values| {
                let mut answer = vec![question[7], question[11] * 2];
                answer.extend(values.into_iter().flat_map(u16::to_be_bytes));
                answer
            },
        );
        let mut bytes = question[..4].to_vec();
        bytes.extend(u16::try_from(answer.len() + 1).ok()?.to_be_bytes());
        bytes.push(question[6]);
        bytes.extend(answer);
        stream.write_all(&bytes).await.ok()?;
    }
}

// ---- a wallbox ---------------------------------------------------------------------------

/// An evcc that is asked for its state, with one charge point.
async fn wallbox() -> Result<Device, TestError> {
    let state: Value = json!({
        "siteTitle": "House",
        "pvPower": 0,
        "loadpoints": [{
            "title": "Garage", "mode": "pv", "connected": true, "charging": false,
            "chargePower": 0, "limitSoc": 50, "vehicleSoc": 40
        }]
    });
    let device = Device::plug_in(move |asked| match asked.what.as_str() {
        "GET /api/state" => Reply::With(200, state.to_string()),
        what if what.starts_with("POST ") => Reply::With(200, "{}".to_owned()),
        _ => Reply::With(404, String::new()),
    });
    device.await
}

/// How often this was ordered.
fn times(wallbox: &Device, order: &str) -> usize {
    let orders = wallbox.orders();
    orders.iter().filter(|asked| asked.what == order).count()
}

// ---- the program -------------------------------------------------------------------------

struct Program {
    child: Child,
    /// Where the page is.
    page: String,
    log: std::path::PathBuf,
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Three ports on `address` that nobody listens on.
fn free_ports(address: Ipv4Addr) -> Result<[String; 3], TestError> {
    // All of them are open at the same time, so they differ.
    let open = [(); 3].map(|()| TcpListener::bind((address, 0)));
    let places = open.iter().flatten().flat_map(TcpListener::local_addr);
    let ports: Vec<String> = places.map(|place| place.port().to_string()).collect();
    ports
        .try_into()
        .map_err(|_| "there are no free ports".into())
}

impl Program {
    fn start(folder: &Path, log: &Path) -> Result<Self, TestError> {
        let here = own_address().to_string();
        let [own, devices, page] = free_ports(here.parse()?)?;
        let output = File::create(log)?;
        let child = Command::new(env!("CARGO_BIN_EXE_cave-home"))
            .args(["run", "--bind", &here, "--port", &own])
            .args(["--device-bind", &here, "--device-port", &devices])
            .args(["--portal-bind", &here, "--portal-port", &page])
            .arg("--data-dir")
            .arg(folder)
            .stdout(output.try_clone()?)
            .stderr(output)
            .spawn()?;
        Ok(Self {
            child,
            page: format!("{here}:{page}"),
            log: log.to_owned(),
        })
    }

    fn said(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    async fn says(&self, what: &str) -> TestResult {
        let said = until(what, || self.said().contains(what).then_some(())).await;
        said.map_err(|error| format!("{error}: {}", self.said()).into())
    }

    /// Asks it to end, as an init system does. It ends well, and says so last.
    async fn stop(mut self) -> Result<String, TestError> {
        let id = self.child.id().to_string();
        let killed = Command::new("kill").args(["-s", "TERM", &id]).status()?;
        assert!(killed.success());
        let status = until("the end", || self.child.try_wait().ok().flatten()).await?;
        let said = self.said();
        assert!(status.success(), "{said}");
        assert!(said.trim_end().ends_with("home stopped cleanly"), "{said}");
        assert!(!said.contains("did not end in time"), "{said}");
        Ok(said)
    }
}

/// The rules have found the sensors of the balance and the forecast at the first start.
fn the_rules_know_its_sensors(said: &str) {
    for id in [
        "sensor.solar_power_to_spare",
        "sensor.solar_energy_today",
        "sensor.estimated_energy_production_today",
    ] {
        let unknown = format!("does not know `{id}`");
        assert!(!said.contains(&unknown), "{said}");
    }
}

/// What the home at `place` answers to `request`.
async fn ask(place: &str, request: String) -> Result<String, TestError> {
    let mut stream = TcpStream::connect(place).await?;
    stream.write_all(request.as_bytes()).await?;
    let mut answer = String::new();
    tokio::time::timeout(WAIT, stream.read_to_string(&mut answer)).await??;
    Ok(answer)
}

/// The cookie of somebody who signs in with what stands in the file of the home.
async fn signed_in(place: &str, folder: &Path) -> Result<String, TestError> {
    let after = |text: &str, before: &str, end: &[char]| {
        let (_, rest) = text.split_once(before)?;
        Some(rest.split(end).next()?.trim().to_owned())
    };
    let head = format!("HTTP/1.1\r\nHost: {place}\r\nConnection: close\r\n");
    let entrance = ask(place, format!("GET /sign-in {head}\r\n")).await?;
    let cookie = after(&entrance, "set-cookie: ", &[';']).ok_or("no cookie")?;
    let token = after(&entrance, "name=\"token\" value=\"", &['"']).ok_or("no form")?;
    let file = std::fs::read_to_string(folder.join("portal-sign-in.txt"))?;
    let known = |name| after(&file, name, &['\n']).ok_or("not in the file");
    let (name, password) = (known("name: ")?, known("password: ")?);
    let form = format!("name={name}&password={password}&token={token}");
    let length = form.len();
    let headers = format!(
        "{head}Origin: http://{place}\r\nCookie: {cookie}\r\nContent-Type: \
         application/x-www-form-urlencoded\r\nContent-Length: {length}\r\n"
    );
    let answer = ask(place, format!("POST /sign-in {headers}\r\n{form}")).await?;
    Ok(after(&answer, "set-cookie: ", &[';']).ok_or("not signed in")?)
}

/// The page about the energy of today, once it has `what`. The rules hear of a new
/// number at once, and the history, from which the page has it, up to a second later.
async fn energy_page(place: &str, cookie: &str, what: &str) -> Result<String, TestError> {
    let head = format!("HTTP/1.1\r\nHost: {place}\r\nConnection: close\r\n");
    let begun = Instant::now();
    loop {
        let page = ask(place, format!("GET /energy {head}Cookie: {cookie}\r\n\r\n")).await?;
        if page.contains(what) {
            return Ok(page);
        }
        if begun.elapsed() > WAIT {
            return Err(format!("the page does not get `{what}`: {page}").into());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// A time zone in which it is about noon: no test begins a new day.
fn where_it_is_noon() -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let hour = now.map_or(12, |now| now.as_secs() / 3600 % 24);
    // The names count to the west: it is five hours less in `Etc/GMT+5`.
    match hour {
        0..=12 => format!("Etc/GMT-{}", 12 - hour),
        _ => format!("Etc/GMT+{}", hour - 12),
    }
}

/// The rules: the car takes what there is to spare, and every two seconds, once
/// the roof has made more than 1.5 kWh today, it may take more. Until then it is
/// to take less: that tells the test that the day is known.
const RULES: &str = r#"
- alias: "The car takes what is to spare"
  triggers:
    - trigger: numeric_state
      entity_id: sensor.solar_power_to_spare
      above: 1500
  conditions:
    - condition: numeric_state
      entity_id: sensor.estimated_energy_production_today
      above: -1
  actions:
    - action: select.select_option
      target:
        entity_id: select.garage_mode
      data:
        option: now
- alias: "A sunny day"
  triggers:
    - trigger: time_pattern
      seconds: "/2"
  conditions:
    - condition: numeric_state
      entity_id: sensor.solar_energy_today
      above: 1.5
      below: 2.5
  actions:
    - action: number.set_value
      target:
        entity_id: number.garage_charge_limit
      data:
        value: 77
- alias: "Nothing yet"
  triggers:
    - trigger: time_pattern
      seconds: "/2"
  conditions:
    - condition: numeric_state
      entity_id: sensor.solar_energy_today
      above: -1
      below: 1.5
  actions:
    - action: number.set_value
      target:
        entity_id: number.garage_charge_limit
      data:
        value: 44
"#;

const NOW: &str = "POST /api/loadpoints/1/mode/now";
const MORE: &str = "POST /api/loadpoints/1/limitsoc/77";

const NOTHING_YET: &str = "POST /api/loadpoints/1/limitsoc/44";

const PASSWORD: &str = "sunny-side-4711";

#[tokio::test(flavor = "multi_thread")]
async fn a_car_is_charged_with_what_the_sun_has_to_spare() -> TestResult {
    let registers = Registers::new(Mutex::new(roof(800, 10_000, 300)));
    let (inverter, wallbox) = (inverter(registers.clone()).await?, wallbox().await?);
    let scratch = Scratch::new()?;
    let folder = scratch.path().join("home");
    std::fs::create_dir_all(&folder)?;
    let settings = format!(
        "homeassistant:
  time_zone: {}
  latitude: 52.5
  longitude: 13.4
sunspec:
  - host: {}
    port: {}
    scan_interval: 1
evcc:
  host: {}
  port: {}
opendtu:
  # Nobody is there.
  host: 127.0.0.1:1
  password: !secret opendtu
solar_forecast:
  roofs:
    - modules_power: 6200
      declination: 30
      azimuth: 180
  production: sensor.roof_total_energy
recorder:
  commit_interval: 1
energy:
  grid:
    power: sensor.meter_power
    energy_from: sensor.meter_energy_consumed
    energy_to: sensor.meter_energy_produced
  roofs:
    - power: sensor.roof_ac_power
      energy: sensor.roof_total_energy
  cars:
    - power: sensor.garage_charging_power
",
        where_it_is_noon(),
        inverter.ip(),
        inverter.port(),
        wallbox.address.ip(),
        wallbox.address.port(),
    );
    std::fs::write(folder.join("configuration.yaml"), settings)?;
    let secrets = format!("opendtu: {PASSWORD}\n");
    std::fs::write(folder.join("secrets.yaml"), secrets)?;
    std::fs::write(folder.join("automations.yaml"), RULES)?;

    let program = Program::start(&folder, &scratch.path().join("first.log"))?;
    program.says("the page of your home is at").await?;
    // It knows them by now, and what they are called.
    let listed = || {
        let output = Command::new(env!("CARGO_BIN_EXE_cave-home"))
            .args(["devices", "--data-dir"])
            .arg(&folder)
            .output();
        let said = output.map(|output| output.stdout).unwrap_or_default();
        let said = String::from_utf8_lossy(&said).into_owned();
        let all = [
            "sensor.roof_ac_power",
            "sensor.meter_power",
            "select.garage_mode",
            "sensor.estimated_energy_production_today",
            "sensor.solar_power_to_spare",
            "sensor.solar_energy_today",
        ];
        all.iter().all(|id| said.contains(id)).then_some(())
    };
    until("the list of the devices", listed).await?;
    // The day of the balance has begun, with 10 kWh at the counter.
    let has_begun = || (times(&wallbox, NOTHING_YET) > 0).then_some(());
    until("the begin of the day", has_begun).await?;
    assert_eq!(times(&wallbox, NOW), 0);
    assert_eq!(times(&wallbox, MORE), 0);

    // The sun comes out.
    *registers.lock() = roof(2600, 12_000, 2100);
    until("the order for the car", || {
        (times(&wallbox, NOW) > 0).then_some(())
    })
    .await?;
    until("the sunny day", || {
        (times(&wallbox, MORE) > 0).then_some(())
    })
    .await?;
    // The family sees it: 2 kWh from the roof, and no counter for the car.
    let cookie = signed_in(&program.page, &folder).await?;
    let page = energy_page(&program.page, &cookie, "<dd>2\u{a0}kWh</dd>").await?;
    assert!(page.contains("Not known: Car"), "{page}");
    let said = program.stop().await?;
    assert!(!said.contains(PASSWORD), "{said}");
    the_rules_know_its_sensors(&said);
    // The forecast keeps what was really made as well.
    let made = std::fs::read_to_string(folder.join("solar-forecast.json"))?;
    assert!(made.contains("sensor.roof_total_energy"), "{made}");

    // Nothing more is made after that, and the day has its 2 kWh all the same.
    let before = times(&wallbox, MORE);
    let program = Program::start(&folder, &scratch.path().join("second.log"))?;
    let again = || (times(&wallbox, MORE) > before).then_some(());
    let came = until("the same day after a restart", again).await;
    came.map_err(|error| format!("{error}: {}", program.said()))?;
    program.stop().await?;
    Ok(())
}
