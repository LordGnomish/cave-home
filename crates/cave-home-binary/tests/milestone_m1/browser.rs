// SPDX-License-Identifier: Apache-2.0
//! The browser on somebody's phone, as far as the home can tell this from one:
//! it keeps its cookies, says where a form comes from, follows nothing by
//! itself, and has a stream for each open page.

use crate::program::{Program, SignIn};
use crate::support::{TestError, TestResult, within};
use serde_json::Value;
use std::collections::BTreeMap;
use std::net::SocketAddr;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// The browser.
pub struct Phone {
    /// Where the page of the home is.
    pub address: SocketAddr,
    cookies: BTreeMap<String, String>,
}

/// The answer to a request.
#[derive(Debug)]
pub struct Answer {
    pub status: u16,
    headers: Vec<(String, String)>,
    pub body: String,
}

impl Answer {
    /// The head of an answer (RFC 9112, sections 4 and 5).
    fn head(head: &str) -> Result<Self, TestError> {
        let mut lines = head.split("\r\n");
        let first = lines.next().ok_or("an empty head")?;
        let status = first
            .strip_prefix("HTTP/1.1 ")
            .and_then(|rest| rest.get(..3))
            .ok_or_else(|| format!("no answer: {first:?}"))?
            .parse()?;
        let headers = lines
            .filter_map(|line| line.split_once(": "))
            .map(|(name, value)| (name.to_ascii_lowercase(), value.to_owned()))
            .collect();
        Ok(Self {
            status,
            headers,
            body: String::new(),
        })
    }

    fn header(&self, name: &str) -> Option<&str> {
        let mut headers = self.headers.iter();
        let found = headers.find(|(header, _)| header == name);
        found.map(|(_, value)| value.as_str())
    }

    /// Where a `303 See Other` leads to.
    pub fn leads_to(&self) -> Option<&str> {
        (self.status == 303)
            .then(|| self.header("location"))
            .flatten()
    }

    /// The form token on a page.
    fn token(&self) -> Result<&str, TestError> {
        between(&self.body, "name=\"token\" value=\"", "\"").ok_or_else(|| "no form".into())
    }
}

/// What stands in `text` between `start` and the next `end`.
fn between<'a>(text: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let (_, rest) = text.split_once(start)?;
    rest.split_once(end).map(|(found, _)| found)
}

/// The tile of a device, as a person sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tile {
    pub name: String,
    pub status: String,
    /// The caption of its button, and what that asks for: the id of the
    /// device and the action. There is none on the tile of a device that is
    /// away.
    pub button: Option<(String, String, String)>,
}

impl Tile {
    fn read(html: &str) -> Option<Self> {
        let button = between(html, "<button", "<span").and_then(|button| {
            let caption = button.split_once('>')?.1;
            let id = between(html, "name=\"entity\" value=\"", "\"")?;
            let action = between(html, "name=\"action\" value=\"", "\"")?;
            Some((caption.to_owned(), id.to_owned(), action.to_owned()))
        });
        Some(Self {
            // It leads to the page of the device.
            name: between(html, "<h3><a ", "</a></h3>")?
                .split_once('>')?
                .1
                .to_owned(),
            status: between(html, "<p class=\"status\" dir=\"auto\">", "</p>")?.to_owned(),
            button,
        })
    }
}

/// All tiles on `page`, in their order.
pub fn tiles(page: &str) -> Vec<Tile> {
    let parts = page.split("<div class=\"tile").skip(1);
    parts.filter_map(Tile::read).collect()
}

/// What an open page is told.
#[derive(Debug, PartialEq, Eq)]
pub enum News {
    /// The home has other devices, rooms or names than before.
    Home,
    /// The device with this id has another state, and this tile.
    Device(String, Tile),
}

/// The stream of an open page.
pub struct OpenPage {
    stream: TcpStream,
    /// What has arrived, without the frame of the parts it came in.
    read: Vec<u8>,
    text: String,
}

impl Phone {
    pub const fn new(address: SocketAddr) -> Self {
        Self {
            address,
            cookies: BTreeMap::new(),
        }
    }

    /// The first line of a request and what every request of a browser has.
    fn head(&self, line: &str) -> String {
        let cookies = self.cookies.iter();
        let cookies: Vec<String> = cookies
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        format!(
            "{line} HTTP/1.1\r\nHost: {}\r\nAccept-Language: en\r\nCookie: {}\r\n",
            self.address,
            cookies.join("; ")
        )
    }

    /// Send `request` on a connection of its own, and keep the cookies of the
    /// answer.
    async fn ask(&mut self, request: String) -> Result<Answer, TestError> {
        let mut read = Vec::new();
        within("an answer to the phone", async {
            let mut stream = TcpStream::connect(self.address).await?;
            stream.write_all(request.as_bytes()).await?;
            stream.read_to_end(&mut read).await
        })
        .await??;
        let read = String::from_utf8(read)?;
        let (head, body) = read.split_once("\r\n\r\n").ok_or("half an answer")?;
        let mut answer = Answer::head(head)?;
        body.clone_into(&mut answer.body);
        if let Some(cookie) = answer.header("set-cookie") {
            let pair = cookie.split(';').next().unwrap_or_default();
            let (name, value) = pair.split_once('=').ok_or("a cookie without a value")?;
            self.cookies.insert(name.to_owned(), value.to_owned());
        }
        Ok(answer)
    }

    /// Go to `path`.
    pub async fn open(&mut self, path: &str) -> Result<Answer, TestError> {
        let request = self.head(&format!("GET {path}")) + "Connection: close\r\n\r\n";
        self.ask(request).await
    }

    /// Send a form. None of its values has a character that has to be
    /// written in another way.
    async fn send(&mut self, path: &str, fields: [(&str, &str); 3]) -> Result<Answer, TestError> {
        let fields = fields.map(|(name, value)| format!("{name}={value}"));
        let form = fields.join("&");
        let request = format!(
            "{}Origin: http://{}\r\nContent-Type: application/x-www-form-urlencoded\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{form}",
            self.head(&format!("POST {path}")),
            self.address,
            form.len()
        );
        self.ask(request).await
    }

    /// Open the page of the home for the first time, and sign in where it
    /// leads to.
    pub async fn sign_in(&mut self, sign_in: &SignIn) -> TestResult {
        let first = self.open("/").await?;
        let way = first.leads_to().ok_or("it does not ask for a sign-in")?;
        let page = self.open(way).await?;
        let fields = [
            ("token", page.token()?),
            ("name", &sign_in.name),
            ("password", &sign_in.password),
        ];
        let answer = self.send(way, fields).await?;
        assert_eq!(answer.leads_to(), Some("/"), "{answer:?}");
        Ok(())
    }

    /// It, once somebody has signed in at `home` with it.
    pub async fn signed_in(mut self, home: &Program) -> Result<Self, TestError> {
        self.sign_in(&home.for_people()?).await?;
        Ok(self)
    }

    /// The page of the home, for somebody who is signed in.
    pub async fn home(&mut self) -> Result<String, TestError> {
        let answer = self.open("/").await?;
        assert_eq!(answer.status, 200, "{answer:?}");
        Ok(answer.body)
    }

    /// Press the button on the tile of the device `name`.
    pub async fn press(&mut self, name: &str) -> TestResult {
        let page = self.open("/").await?;
        let tile = tiles(&page.body).into_iter().find(|tile| tile.name == name);
        let button = tile.and_then(|tile| tile.button);
        let (_, id, action) = button.ok_or_else(|| format!("no button for {name}: {page:?}"))?;
        let token = page.token()?;
        let fields = [("entity", &*id), ("action", &*action), ("token", token)];
        let answer = self.send("/action", fields).await?;
        assert_eq!(answer.leads_to(), Some("/"), "{answer:?}");
        Ok(())
    }

    /// Press the button that adds the device `id`, on the page about new devices.
    /// Returns that page as it is then.
    pub async fn add(&mut self, id: &str) -> Result<String, TestError> {
        let page = self.open("/new-devices").await?;
        let fields = [("entity", id), ("action", "add"), ("token", page.token()?)];
        let answer = self.send("/new-devices", fields).await?;
        assert_eq!(answer.leads_to(), Some("/new-devices"), "{answer:?}");
        Ok(self.open("/new-devices").await?.body)
    }

    /// Open the page and leave it open: it hears what happens in the home.
    pub async fn leave_open(&self) -> Result<OpenPage, TestError> {
        let mut page = OpenPage {
            stream: TcpStream::connect(self.address).await?,
            read: Vec::new(),
            text: String::new(),
        };
        let request = self.head("GET /events") + "Accept: text/event-stream\r\n\r\n";
        page.stream.write_all(request.as_bytes()).await?;
        let head = page.until(b"\r\n\r\n").await?.ok_or("no answer")?;
        let head = Answer::head(&String::from_utf8(head)?)?;
        assert_eq!(head.status, 200, "{head:?}");
        assert_eq!(head.header("content-type"), Some("text/event-stream"));
        Ok(page)
    }

    /// Wait until the tile of the device `name` says `status`, and return it.
    /// `page` is open meanwhile, and whenever it hears something it is loaded
    /// again.
    pub async fn sees(
        &mut self,
        page: &mut OpenPage,
        name: &str,
        status: &str,
    ) -> Result<Tile, TestError> {
        loop {
            let mut tiles = tiles(&self.home().await?).into_iter();
            if let Some(tile) = tiles.find(|tile| tile.name == name && tile.status == status) {
                return Ok(tile);
            }
            let news = page.hears().await?;
            news.ok_or("the page has lost the home")?;
        }
    }
}

impl OpenPage {
    /// The bytes up to and without `end`, `None` if there are no more.
    async fn until(&mut self, end: &[u8]) -> Result<Option<Vec<u8>>, TestError> {
        loop {
            if let Some(at) = self.read.windows(end.len()).position(|part| part == end) {
                let part: Vec<u8> = self.read.drain(..at + end.len()).collect();
                return Ok(Some(part[..at].to_vec()));
            }
            let mut bytes = [0; 4096];
            match within("news for a page", self.stream.read(&mut bytes)).await?? {
                0 => return Ok(None),
                count => self.read.extend_from_slice(&bytes[..count]),
            }
        }
    }

    /// The next thing it hears, `None` when the home has ended the stream.
    /// That the home is still there is no news.
    pub async fn hears(&mut self) -> Result<Option<News>, TestError> {
        loop {
            if let Some((event, rest)) = self.text.split_once("\n\n") {
                let (event, rest) = (event.to_owned(), rest.to_owned());
                self.text = rest;
                match event.as_str() {
                    "event: here\ndata:" => {}
                    "event: home\ndata:" => return Ok(Some(News::Home)),
                    event => {
                        let data = event.strip_prefix("data: ");
                        let data = data.ok_or_else(|| format!("not an event: {event:?}"))?;
                        let data: Value = serde_json::from_str(data)?;
                        let id = data["entity"].as_str().ok_or("no device")?;
                        let tile = data["html"].as_str().and_then(Tile::read);
                        let tile = tile.ok_or("no tile")?;
                        return Ok(Some(News::Device(id.to_owned(), tile)));
                    }
                }
                continue;
            }
            // The next part (RFC 9112, section 7.1): its length, the bytes,
            // and an end of line.
            let Some(length) = self.until(b"\r\n").await? else {
                return Ok(None);
            };
            let length = usize::from_str_radix(&String::from_utf8(length)?, 16)?;
            let mut part = Vec::new();
            while part.len() < length {
                let line = self.until(b"\r\n").await?.ok_or("half a part")?;
                part.extend(line);
                if part.len() < length {
                    part.extend(b"\r\n");
                }
            }
            if length == 0 {
                return Ok(None);
            }
            self.text += &String::from_utf8(part)?;
        }
    }

    /// Wait until it hears that the tile of the device `id` says `status`.
    pub async fn hears_that_it_is(&mut self, id: &str, status: &str) -> TestResult {
        loop {
            match self.hears().await? {
                Some(News::Device(about, tile)) if about == id && tile.status == status => {
                    return Ok(());
                }
                Some(_) => {}
                None => return Err("the page has lost the home".into()),
            }
        }
    }

    /// Wait until the home has ended the stream.
    pub async fn wait_for_the_end(mut self) -> TestResult {
        while self.hears().await?.is_some() {}
        Ok(())
    }
}
