// SPDX-License-Identifier: Apache-2.0
//! The line to a stick: a serial port, played by a pseudo terminal, and a
//! socket.

use cave_home_zigbee::ezsp::port::{Line, Port};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{ControlModes, InputModes, LocalModes, OutputModes, tcgetattr};
use std::fs::File;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::time::timeout;

type TestError = Box<dyn std::error::Error + Send + Sync>;
type TestResult = Result<(), TestError>;

const WAIT: Duration = Duration::from_secs(20);

/// Everything a line could make something else of.
fn all_bytes() -> Vec<u8> {
    (0..=u8::MAX).cycle().take(3000).collect()
}

/// The stick's end of a serial port, and the port.
fn terminal() -> Result<(File, Port), TestError> {
    let stick = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY)?;
    grantpt(&stick)?;
    unlockpt(&stick)?;
    let path = PathBuf::from(ptsname(&stick, Vec::new())?.into_string()?);
    let port = Port::Serial {
        path,
        flow_control: false,
    };
    Ok((File::from(stick), port))
}

async fn read(line: &mut Box<dyn Line>, count: usize) -> Result<Vec<u8>, TestError> {
    let mut read = vec![0; count];
    timeout(WAIT, line.read_exact(&mut read)).await??;
    Ok(read)
}

#[tokio::test]
async fn a_serial_port_passes_every_byte_as_it_is() -> TestResult {
    let (stick, port) = terminal()?;
    let mut line = port.open().await?;
    let settings = tcgetattr(&stick)?;
    assert_eq!(settings.output_speed(), 115_200);
    let kept = LocalModes::ECHO | LocalModes::ICANON | LocalModes::ISIG;
    assert!(!settings.local_modes.intersects(kept));
    let changed = InputModes::ICRNL | InputModes::IXON | InputModes::IXOFF;
    assert!(!settings.input_modes.intersects(changed));
    assert!(!settings.output_modes.contains(OutputModes::OPOST));
    assert!(settings.control_modes.contains(ControlModes::CS8));
    let unwanted = ControlModes::CRTSCTS | ControlModes::PARENB | ControlModes::CSTOPB;
    assert!(!settings.control_modes.intersects(unwanted));

    let sent = all_bytes();
    let mut theirs = stick.try_clone()?;
    let bytes = sent.clone();
    let writing = tokio::task::spawn_blocking(move || theirs.write_all(&bytes));
    assert_eq!(read(&mut line, sent.len()).await?, sent);
    writing.await??;

    let mut theirs = stick.try_clone()?;
    let count = sent.len();
    let reading = tokio::task::spawn_blocking(move || {
        let mut read = vec![0; count];
        theirs.read_exact(&mut read).map(|()| read)
    });
    line.write_all(&sent).await?;
    assert_eq!(timeout(WAIT, reading).await???, sent);
    Ok(())
}

#[tokio::test]
async fn a_stick_that_is_pulled_out_ends_the_line() -> TestResult {
    let (stick, port) = terminal()?;
    let mut line = port.open().await?;
    drop(stick);
    let mut rest = Vec::new();
    timeout(WAIT, line.read_to_end(&mut rest)).await??;
    assert_eq!(rest, [0_u8; 0]);
    Ok(())
}

#[tokio::test]
async fn a_line_that_is_dropped_gives_the_port_back() -> TestResult {
    let (stick, port) = terminal()?;
    let line = port.open().await?;
    // Two programs at one stick would take each other's bytes.
    assert!(port.open().await.is_err());
    drop(line);
    let again = timeout(WAIT, async {
        loop {
            if let Ok(line) = port.open().await {
                return line;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    let mut line = again.await?;
    let mut theirs = stick.try_clone()?;
    theirs.write_all(&[1, 2, 3])?;
    assert_eq!(read(&mut line, 3).await?, [1, 2, 3]);
    Ok(())
}

#[tokio::test]
async fn what_is_no_serial_port_is_refused() -> TestResult {
    for path in ["/dev/null", "/dev/there-is-no-such-port"] {
        assert!(Port::from_text(path).open().await.is_err(), "{path}");
    }
    Ok(())
}

#[tokio::test]
async fn a_stick_on_the_network_is_a_line_as_well() -> TestResult {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let port = Port::from_text(&format!("tcp://{address}"));
    let (line, accepted) = tokio::join!(port.open(), listener.accept());
    let (mut line, (mut stick, _)) = (line?, accepted?);
    let sent = all_bytes();
    line.write_all(&sent).await?;
    let mut heard = vec![0; sent.len()];
    timeout(WAIT, stick.read_exact(&mut heard)).await??;
    assert_eq!(heard, sent);
    stick.write_all(&sent).await?;
    assert_eq!(read(&mut line, sent.len()).await?, sent);
    drop(stick);
    let mut rest = Vec::new();
    timeout(WAIT, line.read_to_end(&mut rest)).await??;
    assert_eq!(rest, [0_u8; 0]);
    Ok(())
}
