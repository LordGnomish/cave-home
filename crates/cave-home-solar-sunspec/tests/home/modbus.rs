// SPDX-License-Identifier: Apache-2.0
//! Registers that are read and written, and a device that does not answer as
//! it should.

use crate::device::{Device, Mood};
use cave_home_energy::Address;
use cave_home_energy::testing::{TestError, TestResult, impatient, quick, within};
use cave_home_solar_sunspec::modbus::{Client, ModbusError, Refusal};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn client(device: &Device) -> Result<Client, TestError> {
    let address = Address::read(&device.address.to_string(), 502)?;
    Ok(Client::new(address, quick()))
}

/// Registers from 100 on: 0, 1, 2, …
async fn counting() -> Result<Device, TestError> {
    let device = Device::plug_in().await?;
    let values: Vec<u16> = (0..200).collect();
    device.put(1, 100, &values);
    Ok(device)
}

#[tokio::test]
async fn registers_are_read_and_written() -> TestResult {
    let device = counting().await?;
    let client = client(&device)?;
    assert_eq!(client.read_holding(1, 102, 3).await, Ok(vec![2, 3, 4]));
    let most = client.read_holding(1, 100, 125).await;
    assert_eq!(most.map(|values| values.len()), Ok(125));
    assert_eq!(client.read_input(1, 199, 1).await, Ok(vec![99]));
    assert_eq!(client.write_one(1, 101, 0xABCD).await, Ok(()));
    assert_eq!(client.write(1, 102, &[7, 0xFFFF]).await, Ok(()));
    let written = client.read_holding(1, 100, 4).await;
    assert_eq!(written, Ok(vec![0, 0xABCD, 7, 0xFFFF]));
    assert_eq!(device.connections(), (1, 1), "one connection for all of it");
    let functions: Vec<u8> = device.asked().iter().map(|asked| asked.1).collect();
    assert_eq!(functions, [3, 3, 4, 6, 16, 3]);
    Ok(())
}

#[tokio::test]
async fn more_than_fits_into_one_question_is_not_asked() -> TestResult {
    let device = counting().await?;
    let client = client(&device)?;
    let too_much = Err(ModbusError::NotPossible);
    assert_eq!(client.read_holding(1, 100, 0).await, too_much);
    assert_eq!(client.read_holding(1, 100, 126).await, too_much);
    assert_eq!(client.read_holding(1, 65_535, 2).await, too_much);
    let too_much = Err(ModbusError::NotPossible);
    assert_eq!(client.write(1, 100, &[]).await, too_much);
    assert_eq!(client.write(1, 100, &[0; 124]).await, too_much);
    assert_eq!(client.write(1, 65_535, &[0; 2]).await, too_much);
    assert_eq!(client.write(1, 100, &[0; 123]).await, Ok(()));
    assert_eq!(device.asked().len(), 1);
    // The last register there can be.
    device.put(1, 65_535, &[9]);
    assert_eq!(client.read_holding(1, 65_535, 1).await, Ok(vec![9]));
    Ok(())
}

#[tokio::test]
async fn a_device_says_why_it_does_not_do_something() -> TestResult {
    let device = counting().await?;
    let client = client(&device)?;
    let no_address = Err(ModbusError::Refused(Refusal::NoSuchAddress));
    assert_eq!(client.read_holding(1, 5000, 1).await, no_address);
    assert_eq!(client.read_holding(2, 100, 1).await, no_address);
    for (code, why) in [
        (1, Refusal::NoSuchFunction),
        (3, Refusal::NoSuchValue),
        (4, Refusal::Failed),
        (5, Refusal::Working),
        (6, Refusal::Busy),
        (10, Refusal::NoWay),
        (11, Refusal::NobodyBehind),
        (99, Refusal::Other(99)),
    ] {
        device.is(Mood::Refuses(code));
        let answer = client.read_holding(1, 100, 1).await;
        assert_eq!(answer, Err(ModbusError::Refused(why)));
    }
    let told = ModbusError::Refused(Refusal::Busy).to_string();
    assert_eq!(told, "the device refuses: it is busy");
    device.is(Mood::Well);
    assert_eq!(client.read_holding(1, 100, 1).await, Ok(vec![0]));
    assert_eq!(device.connections(), (1, 1), "that is no reason to hang up");
    Ok(())
}

/// Each of them ends the connection: nobody knows what comes behind it.
#[tokio::test]
async fn an_answer_that_is_none_is_not_taken() -> TestResult {
    let device = counting().await?;
    let client = client(&device)?;
    let strange: [(&str, &[u8]); 9] = [
        ("another protocol", &[0, 1, 0, 5, 1, 3, 2, 0, 0]),
        ("no length", &[0, 0, 0, 0, 1]),
        ("too long", &[0, 0, 0xFF, 0xFF, 1, 3]),
        ("another unit", &[0, 0, 0, 5, 9, 3, 2, 0, 0]),
        ("another function", &[0, 0, 0, 5, 1, 4, 2, 0, 0]),
        ("too few values", &[0, 0, 0, 3, 1, 3, 0]),
        ("too many values", &[0, 0, 0, 7, 1, 3, 4, 0, 0, 0, 0]),
        ("fewer values than it says", &[0, 0, 0, 4, 1, 3, 2, 0]),
        ("a refusal without a reason", &[0, 0, 0, 2, 1, 0x83]),
    ];
    let began = Instant::now();
    for (count, (what, bytes)) in strange.into_iter().enumerate() {
        device.is(Mood::Says(bytes.to_vec()));
        let answer = client.read_holding(1, 100, 1).await;
        assert_eq!(answer, Err(ModbusError::Strange), "{what}");
        assert_eq!(device.connections().1, count + 1, "{what}");
    }
    // 10, 20 and 40 milliseconds before the second to the fourth connection,
    // and 80 before each later one.
    assert!(began.elapsed() >= Duration::from_millis(470));
    // What was written is not what the device says it has written.
    device.is(Mood::Says(vec![0, 0, 0, 6, 1, 6, 0, 100, 0, 8]));
    let answer = client.write_one(1, 100, 7).await;
    assert_eq!(answer, Err(ModbusError::Strange));
    device.is(Mood::Says(vec![0, 0, 0, 6, 1, 16, 0, 100, 0, 1]));
    let answer = client.write(1, 100, &[7, 8]).await;
    assert_eq!(answer, Err(ModbusError::Strange));
    device.is(Mood::Well);
    assert_eq!(client.read_holding(1, 101, 1).await, Ok(vec![1]));
    Ok(())
}

/// The answer to the first question comes when the second one is asked.
#[tokio::test]
async fn an_answer_that_comes_too_late_is_not_the_answer_to_the_next_question() -> TestResult {
    let device = counting().await?;
    let address = Address::read(&device.address.to_string(), 502)?;
    let client = Client::new(address, impatient());
    device.is(Mood::Slow(Duration::from_millis(600)));
    let answer = client.read_holding(1, 105, 1).await;
    assert_eq!(answer, Err(ModbusError::Silence));
    device.is(Mood::Well);
    assert_eq!(client.read_holding(1, 107, 1).await, Ok(vec![7]));
    Ok(())
}

/// Whoever asks does not wait any longer. The next question is not mixed up
/// with that one.
#[tokio::test]
async fn a_question_that_is_given_up_leaves_nothing_behind() -> TestResult {
    let device = counting().await?;
    let client = client(&device)?;
    assert_eq!(client.read_holding(1, 100, 1).await, Ok(vec![0]));
    device.is(Mood::Slow(Duration::from_millis(100)));
    let short = Duration::from_millis(20);
    let given_up = tokio::time::timeout(short, client.read_holding(1, 105, 1)).await;
    assert!(given_up.is_err());
    device.is(Mood::Well);
    assert_eq!(client.read_holding(1, 107, 1).await, Ok(vec![7]));
    Ok(())
}

#[tokio::test]
async fn several_who_ask_have_one_connection_and_one_question_at_a_time() -> TestResult {
    let device = counting().await?;
    device.is(Mood::Slow(Duration::from_millis(2)));
    let client = Arc::new(client(&device)?);
    let asking: Vec<_> = (0..20)
        .map(|value| {
            let client = client.clone();
            tokio::spawn(async move { client.read_holding(1, 100 + value, 1).await })
        })
        .collect();
    for (value, answer) in (0..).zip(asking) {
        assert_eq!(within("an answer", answer).await??, Ok(vec![value]));
    }
    assert_eq!(device.connections(), (1, 1));
    Ok(())
}

/// Many devices close a connection on which nothing is said for a while.
#[tokio::test]
async fn a_connection_the_device_has_closed_is_opened_again() -> TestResult {
    let device = counting().await?;
    let client = client(&device)?;
    for count in 1..4 {
        assert_eq!(client.read_holding(1, 103, 1).await, Ok(vec![3]));
        assert_eq!(device.connections(), (1, count));
        // It has to wait for the next question to be able to hang up.
        tokio::time::sleep(Duration::from_millis(20)).await;
        device.hang_up();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Ok(())
}

/// An order goes out on a connection that is open.
#[tokio::test]
async fn an_order_after_a_while_is_carried_out() -> TestResult {
    let device = counting().await?;
    let client = client(&device)?;
    assert_eq!(client.read_holding(1, 100, 1).await, Ok(vec![0]));
    tokio::time::sleep(Duration::from_millis(20)).await;
    device.hang_up();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(client.write_one(1, 100, 5).await, Ok(()));
    assert_eq!(client.read_holding(1, 100, 1).await, Ok(vec![5]));
    Ok(())
}

/// Nobody knows whether it was written, so it is not written again.
#[tokio::test]
async fn an_order_goes_out_once() -> TestResult {
    let device = counting().await?;
    let client = client(&device)?;
    assert_eq!(client.read_holding(1, 100, 1).await, Ok(vec![0]));
    device.is(Mood::HangsUp);
    let answer = client.write_one(1, 100, 5).await;
    assert_eq!(answer, Err(ModbusError::Silence));
    let writes = device.asked().iter().filter(|asked| asked.1 == 6).count();
    assert_eq!(writes, 1);
    Ok(())
}

#[tokio::test]
async fn the_pauses_grow_while_nobody_is_there() -> TestResult {
    let mut device = counting().await?;
    device.unplug().await;
    let client = client(&device)?;
    let began = Instant::now();
    // 10, 20, 40, 80 and 80 milliseconds before the second to the sixth.
    for _ in 0..6 {
        let answer = client.read_holding(1, 100, 1).await;
        assert_eq!(answer, Err(ModbusError::NoConnection));
    }
    let taken = began.elapsed();
    assert!(taken >= Duration::from_millis(230), "{taken:?}");
    device.plug_in_again().await?;
    assert_eq!(client.read_holding(1, 100, 1).await, Ok(vec![0]));
    Ok(())
}
