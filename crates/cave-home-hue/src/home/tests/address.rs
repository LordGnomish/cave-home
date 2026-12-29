// SPDX-License-Identifier: Apache-2.0
//! The bridge keeps its address while it is away.

use super::bridge::TestBridge;
use super::support::TestResult;
use std::io::ErrorKind;
use std::net::SocketAddr;
use tokio::net::{TcpListener, TcpStream};

#[tokio::test]
async fn nobody_gets_the_address_of_a_device_that_is_away() -> TestResult {
    let mut bridge = TestBridge::start(Vec::new()).await?;
    let address = bridge.host().parse::<SocketAddr>()?;
    bridge.goes_away().await;

    address_is_in_use(TcpListener::bind(address).await)?;
    connection_is_refused(TcpStream::connect(address).await)?;

    let mut others = Vec::new();
    for _ in 0..200 {
        others.push(TcpListener::bind("127.0.0.1:0").await?);
    }
    for listener in &others {
        if listener.local_addr()?.port() == address.port() {
            return Err("another listener got the port of the bridge".into());
        }
    }
    bridge.comes_back().await?;
    let connection = TcpStream::connect(address).await?;
    drop(connection);
    drop(others);

    for _ in 0..10 {
        let _open = TcpStream::connect(address).await?;
        bridge.goes_away().await;
        bridge.comes_back().await?;
        let _back = TcpStream::connect(address).await?;
    }

    // From now on it holds the new address. Whoever gets the old one is no matter
    // of this test, because that can be another test at this very moment.
    bridge.moves().await?;
    let new_address = bridge.host().parse::<SocketAddr>()?;
    assert_ne!(new_address, address);
    bridge.goes_away().await;
    address_is_in_use(TcpListener::bind(new_address).await)?;
    Ok(())
}

fn address_is_in_use(result: std::io::Result<TcpListener>) -> TestResult {
    match result {
        Err(error) if error.kind() == ErrorKind::AddrInUse => Ok(()),
        Err(error) => Err(error.into()),
        Ok(_) => Err("the address of the bridge could be bound".into()),
    }
}

fn connection_is_refused(result: std::io::Result<TcpStream>) -> TestResult {
    match result {
        Err(error) if error.kind() == ErrorKind::ConnectionRefused => Ok(()),
        Err(error) => Err(error.into()),
        Ok(_) => Err("a connection to the bridge that is away was taken".into()),
    }
}
