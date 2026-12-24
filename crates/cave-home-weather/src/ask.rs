// SPDX-License-Identifier: Apache-2.0
//! Asks the weather service.
//!
//! Its terms are at <https://api.met.no/doc/TermsOfService>: a client has a name,
//! says which forecast it has already, takes packed answers and follows
//! redirects. What went wrong is told without the place of the home.

use crate::WeatherError;
use crate::pace::Named;
use cave_home_automation::place::Place;
use flate2::read::MultiGzDecoder;
use reqwest::header::{
    ACCEPT, ACCEPT_ENCODING, CONTENT_ENCODING, DATE, EXPIRES, HeaderMap, HeaderName,
    IF_MODIFIED_SINCE, LAST_MODIFIED, LOCATION, RETRY_AFTER,
};
use reqwest::redirect::Policy;
use reqwest::{Client, Response, StatusCode, Url};
use std::io::Read as _;
use std::net::IpAddr;
use std::time::Duration;
use thiserror::Error;

/// How long a connection may take, and the whole answer.
const CONNECT: Duration = Duration::from_secs(10);
const WHOLE: Duration = Duration::from_secs(60);

/// The longest answer. One has a hundred kilobytes.
pub const MAX_BYTES: usize = 5 * 1024 * 1024;

/// How often the service can send the home on to another address.
const MOST_WAYS: usize = 5;

/// The address of a service. Nobody on the way hears what is asked, so there has
/// to be `https`, but for a service on this computer.
pub fn service(service: &str) -> Result<Url, WeatherError> {
    let url = Url::parse(service).map_err(|_| WeatherError::Service)?;
    let host = url.host_str().ok_or(WeatherError::Service)?;
    let number: Result<IpAddr, _> = host.trim_matches(['[', ']']).parse();
    let is_here = host == "localhost" || number.is_ok_and(|address| address.is_loopback());
    if url.scheme() == "https" || url.scheme() == "http" && is_here {
        Ok(url)
    } else {
        Err(WeatherError::Service)
    }
}

/// The address at which the forecast for `place` is.
///
/// This is where the place leaves the house: rounded to two decimals of a
/// degree, and the height to 50 metres.
pub fn address(service: &str, place: &Place) -> Result<Url, WeatherError> {
    let mut url = self::service(service)?;
    let degrees = |number: f64| {
        let text = format!("{number:.2}");
        if text == "-0.00" {
            "0.00".to_owned()
        } else {
            text
        }
    };
    let mut query = url.query_pairs_mut();
    query.append_pair("lat", &degrees(place.latitude()));
    query.append_pair("lon", &degrees(place.longitude()));
    // Nobody lives higher or lower, and the service takes nothing else.
    let height = (place.height().clamp(-500.0, 9000.0) / 50.0).round() * 50.0;
    // A home that does not know its height has 0. The service knows the ground.
    if height != 0.0 {
        query.append_pair("altitude", &format!("{height:.0}"));
    }
    drop(query);
    Ok(url)
}

/// What the service has said about its answer.
#[derive(Debug)]
pub struct Answer {
    /// `None` if the home has the newest forecast already.
    pub bytes: Option<Vec<u8>>,
    /// For the next question.
    pub modified: Option<String>,
    pub named: Named,
    /// Whether the service says that it will stop answering like this.
    pub is_old: bool,
}

/// Why there is no answer.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Trouble {
    #[error("the weather service does not answer")]
    Slow,
    #[error("the weather service cannot be reached")]
    Unreachable,
    #[error("the weather service does not want to be asked by your home")]
    Unwanted,
    #[error("the weather service has asked for a pause")]
    Pause,
    #[error("the weather service answers with an error ({0})")]
    Status(u16),
    #[error("the weather service sends your home on to an address without protection")]
    Unprotected,
    #[error("the weather service sends your home on and on")]
    Around,
    #[error("the weather service sends something that is no forecast")]
    Nonsense,
    #[error("your home cannot ask the weather service")]
    NoClient,
}

impl Trouble {
    /// Whether nobody got through to the service.
    pub const fn is_silence(&self) -> bool {
        matches!(self, Self::Slow | Self::Unreachable | Self::NoClient)
    }
}

/// A [`Trouble`], and how long the service wants to be left alone.
#[derive(Debug)]
pub struct Failure {
    pub trouble: Trouble,
    pub wait: Option<Duration>,
}

impl From<Trouble> for Failure {
    fn from(trouble: Trouble) -> Self {
        Self {
            trouble,
            wait: None,
        }
    }
}

/// Asks as `name`.
pub fn client(name: &str) -> Result<Client, Trouble> {
    let client = Client::builder()
        .user_agent(name)
        .connect_timeout(CONNECT)
        .timeout(WHOLE)
        .redirect(Policy::none())
        .referer(false)
        .build();
    client.map_err(|_| Trouble::NoClient)
}

/// Asks for the forecast at `url`, of which the home has the one that was
/// `modified` then.
pub async fn ask(client: &Client, url: &Url, modified: Option<&str>) -> Result<Answer, Failure> {
    let asked = tokio::time::timeout(WHOLE, follow(client, url, modified)).await;
    asked.unwrap_or_else(|_| Err(Trouble::Slow.into()))
}

async fn follow(client: &Client, url: &Url, modified: Option<&str>) -> Result<Answer, Failure> {
    let mut url = url.clone();
    for _ in 0..=MOST_WAYS {
        let mut request = client.get(url.clone());
        request = request
            .header(ACCEPT, "application/json")
            .header(ACCEPT_ENCODING, "gzip");
        if let Some(modified) = modified {
            request = request.header(IF_MODIFIED_SINCE, modified);
        }
        // The error of the library has the address in it, and that the place.
        let answer = request.send().await.map_err(|error| trouble(&error))?;
        let (status, headers) = (answer.status(), answer.headers());
        let named = Named {
            date: header(headers, &DATE),
            expires: header(headers, &EXPIRES),
        };
        let new = header(headers, &LAST_MODIFIED);
        if status == StatusCode::NOT_MODIFIED {
            return Ok(Answer {
                bytes: None,
                modified: new.or_else(|| modified.map(str::to_owned)),
                named,
                is_old: false,
            });
        }
        if status.is_redirection() {
            let location = header(headers, &LOCATION).ok_or(Trouble::Nonsense)?;
            let next = url
                .join(&location)
                .ok()
                .filter(|url| url.scheme() == "https");
            url = next.ok_or(Trouble::Unprotected)?;
            continue;
        }
        let is_old = status == StatusCode::NON_AUTHORITATIVE_INFORMATION;
        if status != StatusCode::OK && !is_old {
            return Err(refused(&answer));
        }
        return Ok(Answer {
            bytes: Some(body(answer).await?),
            modified: new,
            named,
            is_old,
        });
    }
    Err(Trouble::Around.into())
}

fn trouble(error: &reqwest::Error) -> Trouble {
    if error.is_timeout() {
        Trouble::Slow
    } else {
        Trouble::Unreachable
    }
}

fn header(headers: &HeaderMap, name: &HeaderName) -> Option<String> {
    const LONGEST: usize = 200;
    let value = headers.get(name)?.to_str().ok()?;
    (value.len() <= LONGEST).then(|| value.to_owned())
}

fn refused(answer: &Response) -> Failure {
    let trouble = match answer.status() {
        StatusCode::FORBIDDEN | StatusCode::UNAUTHORIZED => Trouble::Unwanted,
        StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE => Trouble::Pause,
        status => Trouble::Status(status.as_u16()),
    };
    let wait = header(answer.headers(), &RETRY_AFTER);
    let wait = wait.and_then(|wait| wait.trim().parse().ok());
    Failure {
        trouble,
        wait: wait.map(Duration::from_secs),
    }
}

async fn body(mut answer: Response) -> Result<Vec<u8>, Trouble> {
    let is_packed = header(answer.headers(), &CONTENT_ENCODING)
        .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("gzip"));
    let mut bytes = Vec::new();
    while let Some(chunk) = answer.chunk().await.map_err(|error| trouble(&error))? {
        if bytes.len() + chunk.len() > MAX_BYTES {
            return Err(Trouble::Nonsense);
        }
        bytes.extend_from_slice(&chunk);
    }
    if is_packed {
        unpacked(&bytes)
    } else {
        Ok(bytes)
    }
}

/// What is packed in `bytes`, which can be much longer than they are.
fn unpacked(bytes: &[u8]) -> Result<Vec<u8>, Trouble> {
    let most = u64::try_from(MAX_BYTES).unwrap_or(u64::MAX);
    let mut whole = Vec::new();
    let read = MultiGzDecoder::new(bytes)
        .take(most + 1)
        .read_to_end(&mut whole);
    match read {
        Ok(length) if length <= MAX_BYTES => Ok(whole),
        _ => Err(Trouble::Nonsense),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use std::io::Write as _;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// About a kilometre, and no more of the place leaves the house.
    #[test]
    fn the_place_is_rounded() -> TestResult {
        for (place, expected) in [
            ((59.913_868_8, 10.752_245_4, 23.0), "lat=59.91&lon=10.75"),
            ((59.916, 10.755_1, 26.0), "lat=59.92&lon=10.76&altitude=50"),
            (
                (-33.868_82, -151.209_29, 1249.0),
                "lat=-33.87&lon=-151.21&altitude=1250",
            ),
            ((-0.004, 0.0, -430.0), "lat=0.00&lon=0.00&altitude=-450"),
            (
                (90.0, -180.0, 90_000.0),
                "lat=90.00&lon=-180.00&altitude=9000",
            ),
        ] {
            let place = Place::new(place.0, place.1, place.2)?;
            let url = address(crate::SERVICE, &place)?;
            assert_eq!(url.query(), Some(expected));
            assert_eq!(url.host_str(), Some("api.met.no"));
        }
        let place = Place::new(1.0, 1.0, 0.0)?;
        for service in [
            "",
            "api.met.no",
            "ftp://example.org/",
            "https://",
            "file:///x",
            "http://example.org/",
        ] {
            assert_eq!(
                address(service, &place),
                Err(WeatherError::Service),
                "{service}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_packed_answer_is_not_longer_than_another_one() -> TestResult {
        let pack = |length: usize| -> std::io::Result<Vec<u8>> {
            let mut packed = GzEncoder::new(Vec::new(), Compression::fast());
            packed.write_all(&vec![b' '; length])?;
            packed.finish()
        };
        assert_eq!(
            unpacked(&pack(MAX_BYTES)?).map(|whole| whole.len()),
            Ok(MAX_BYTES)
        );
        assert_eq!(unpacked(&pack(MAX_BYTES + 1)?), Err(Trouble::Nonsense));
        assert_eq!(unpacked(b"no gzip"), Err(Trouble::Nonsense));
        let half = pack(1000)?;
        assert_eq!(unpacked(&half[..half.len() / 2]), Err(Trouble::Nonsense));
        Ok(())
    }
}
