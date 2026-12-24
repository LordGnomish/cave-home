// SPDX-License-Identifier: Apache-2.0
//! Handing one message to a server of somebody else.

use crate::runtime::message::Message;
use crate::runtime::now;
use crate::runtime::settings::{Kind, Way};
use lettre::message::header::ContentType;
use lettre::message::{Mailbox, MessageBuilder};
use lettre::transport::smtp;
use lettre::transport::smtp::authentication::{Credentials, DEFAULT_MECHANISMS};
use lettre::transport::smtp::client::{
    AsyncSmtpConnection, Certificate as MailCertificate, TlsParameters,
};
use lettre::transport::smtp::extension::ClientId;
use reqwest::header::RETRY_AFTER;
use reqwest::redirect::Policy;
use reqwest::{Certificate, Client, RequestBuilder, Response, StatusCode};
use serde_json::json;
use std::error::Error;
use std::io;
use std::time::{Duration, UNIX_EPOCH};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc2822;

use tokio::time::{sleep, timeout};

/// Why a message that a server has got has to wait: also whoever takes it twice is
/// to know.
const NO_ANSWER: &str = "it does not answer, and may have the message already";
const HANGS_UP: &str = "it hangs up without an answer, and may have the message already";

/// What helps against a certificate that is not accepted.
const NO_TRUST: &str = "its certificate is not one to trust — `certificate` can name a file with \
                        the right one";

/// How long a mail server has to say goodbye. Nothing depends on it.
const GOODBYE: Duration = Duration::from_secs(1);

/// Why a message was not taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// For a person, as the end of a sentence.
    pub why: String,
    pub then: Then,
}

/// What becomes of a message that was not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Then {
    /// Nothing is taken at the moment. All of them wait, for this long at least.
    AllWait(Duration),
    /// This one was not taken, and others may be: they go first.
    OthersFirst,
    /// It will never be taken.
    GiveUp,
}

impl Failure {
    /// The server is not there, or takes nothing.
    pub fn later(why: impl Into<String>) -> Self {
        Self {
            why: why.into(),
            then: Then::AllWait(Duration::ZERO),
        }
    }

    /// The server is there, and has trouble with this message.
    pub fn others_first(why: impl Into<String>) -> Self {
        Self {
            why: why.into(),
            then: Then::OthersFirst,
        }
    }

    /// Something that will never work as it is.
    fn never(why: impl Into<String>) -> Self {
        Self {
            why: why.into(),
            then: Then::GiveUp,
        }
    }
}

/// The one who hands messages to one server.
pub enum Sender {
    Web(Web),
    Mail(Box<Mail>),
}

/// How a message is handed to a web server.
pub struct Web {
    client: Client,
    patience: Duration,
    address: String,
    token: Option<String>,
    form: Form,
}

enum Form {
    /// Another server for the ntfy app, on this topic.
    Ntfy(String),
    Webhook,
    /// The one that wakes iPhones. The topic is part of the address.
    WakeUp,
}

/// How a letter is handed to a mail server.
pub struct Mail {
    server: String,
    port: u16,
    starttls: bool,
    tls: TlsParameters,
    sign_in: Option<Credentials>,
    patience: Duration,
    from: Mailbox,
    to: Mailbox,
}

impl Sender {
    /// The one for `way`, which has `patience` with its server.
    ///
    /// # Errors
    /// Why the way cannot be used.
    pub fn new(way: &Way, patience: Duration) -> Result<Self, String> {
        let certificate = way.certificate.as_ref().map(|path| {
            std::fs::read(path).map_err(|error| {
                let path = path.display();
                format!("its certificate `{path}` cannot be read ({error})")
            })
        });
        let certificate = certificate.transpose()?;
        let web = |address: &str, form| {
            Ok(Self::Web(Web {
                client: client(patience, certificate.as_deref())?,
                patience,
                address: address.to_owned(),
                token: way.secret.clone(),
                form,
            }))
        };
        match &way.kind {
            Kind::Webhook { address } => web(address, Form::Webhook),
            Kind::Ntfy { server, topic } => web(server, Form::Ntfy(topic.clone())),
            Kind::Email {
                server,
                port,
                starttls,
                user,
                from,
                to,
            } => {
                let mut tls = TlsParameters::builder(server.clone());
                if let Some(pem) = &certificate {
                    let certificate = MailCertificate::from_pem(pem);
                    tls = tls.add_root_certificate(certificate.map_err(no_certificate)?);
                }
                let tls = tls.build().map_err(|error| error.to_string())?;
                let sign_in = user.clone().zip(way.secret.clone());
                let mailbox = |text: &str| {
                    text.parse::<Mailbox>()
                        .map_err(|_| format!("`{text}` is no e-mail address"))
                };
                Ok(Self::Mail(Box::new(Mail {
                    server: server.clone(),
                    port: *port,
                    starttls: *starttls,
                    tls,
                    sign_in: sign_in.map(Credentials::from),
                    patience,
                    from: mailbox(from)?,
                    to: mailbox(to)?,
                })))
            }
        }
    }

    /// The one for the server at `address` that wakes iPhones.
    pub fn for_iphones(address: &str, patience: Duration) -> Result<Self, String> {
        Ok(Self::Web(Web {
            client: client(patience, None)?,
            patience,
            address: address.to_owned(),
            token: None,
            form: Form::WakeUp,
        }))
    }

    /// Hand `message` over, with which the server has had trouble `tries` times.
    /// It has been taken when this returns. The server has its time for it, and
    /// no more than usual as soon as `others_come` is done.
    pub async fn send(
        &self,
        message: &Message,
        tries: u32,
        others_come: impl Future<Output = ()> + Send,
    ) -> Result<(), Failure> {
        match self {
            Self::Web(web) => web.send(message, tries, others_come).await,
            Self::Mail(mail) => mail.send(message, tries, others_come).await,
        }
    }

    /// Whether a message takes the place of older ones with the same name there.
    pub const fn replaces(&self) -> bool {
        matches!(
            self,
            Self::Web(Web {
                form: Form::Ntfy(_),
                ..
            })
        )
    }
}

fn no_certificate(error: impl std::fmt::Display) -> String {
    format!("its certificate is none ({error})")
}

fn client(patience: Duration, certificate: Option<&[u8]>) -> Result<Client, String> {
    let mut client = Client::builder()
        .user_agent("cave-home")
        // Whoever has taken longer than this to connect is not there, and
        // whoever has a message and does not answer is. For the same reason each
        // message has a connection of its own: an old one may lead nowhere.
        .connect_timeout(patience / 2)
        .pool_max_idle_per_host(0)
        // A message goes where the person who wrote the address wants it.
        .redirect(Policy::none());
    if let Some(pem) = certificate {
        client = client.add_root_certificate(Certificate::from_pem(pem).map_err(no_certificate)?);
    }
    client.build().map_err(|error| error.to_string())
}

impl Web {
    fn request(&self, message: &Message) -> RequestBuilder {
        let request = match &self.form {
            Form::Webhook => self.client.post(&self.address).json(message),
            Form::Ntfy(topic) => {
                // <https://docs.ntfy.sh/publish/#publish-as-json>
                let mut body = json!({
                    "topic": topic,
                    "message": message.text,
                    "tags": message.tags,
                    "actions": message.actions,
                    "sequence_id": message.sequence(),
                    "markdown": message.content_type.is_some(),
                });
                let maybe = [
                    ("title", message.title.as_ref().map(|it| json!(it))),
                    ("priority", message.priority.map(|it| json!(it))),
                    ("click", message.click.as_ref().map(|it| json!(it))),
                    ("icon", message.icon.as_ref().map(|it| json!(it))),
                    (
                        "attach",
                        message.attachment.as_ref().map(|it| json!(it.url)),
                    ),
                    (
                        "filename",
                        message.attachment.as_ref().map(|it| json!(it.name)),
                    ),
                ];
                for (name, value) in maybe {
                    if let Some(value) = value {
                        body[name] = value;
                    }
                }
                self.client.post(format!("{}/", self.address)).json(&body)
            }
            // <https://docs.ntfy.sh/config/#ios-instant-notifications>
            Form::WakeUp => self
                .client
                .post(format!("{}/{}", self.address, message.topic))
                .header("X-Poll-ID", &message.id),
        };
        match &self.token {
            Some(token) => request.bearer_auth(token),
            None => request,
        }
    }

    async fn send(
        &self,
        message: &Message,
        tries: u32,
        others_come: impl Future<Output = ()> + Send,
    ) -> Result<(), Failure> {
        let sent = self.request(message).send();
        let sent = in_time(sent, self.patience, tries, others_come).await;
        // It has the message, and this may be about the message.
        let Some(sent) = sent else {
            return Err(Failure::others_first(NO_ANSWER));
        };
        match sent {
            Ok(answer) => verdict(&answer),
            Err(error) if is_about_certificate(&error) => Err(Failure::later(NO_TRUST)),

            Err(error) if error.is_builder() => {
                Err(Failure::never("its password or its address cannot be sent"))
            }
            Err(error) if error.is_connect() => Err(Failure::later("it cannot be reached")),
            Err(_) => Err(Failure::others_first(HANGS_UP)),
        }
    }
}

/// How long a server has for a message with which it has had trouble `tries`
/// times. One that needs longer than usual to say that it has it is not to get
/// it for hours, and one that never says so is not to hold up the others.
fn patience_with(usual: Duration, tries: u32) -> Duration {
    usual * 2_u32.pow(tries.min(2))
}

/// What comes of `step`, `None` if it takes longer than a message with `tries`
/// may. With the usual time over, it ends when `others_come`.
async fn in_time<T>(
    step: impl Future<Output = T> + Send,
    usual: Duration,
    tries: u32,
    others_come: impl Future<Output = ()> + Send,
) -> Option<T> {
    let too_long = async {
        sleep(usual).await;
        others_come.await;
    };
    tokio::select! {
        done = timeout(patience_with(usual, tries), step) => done.ok(),
        () = too_long => None,
    }
}

/// Whether the certificate of the server was not accepted. The error that says
/// so is somewhere below the one that is seen.
fn is_about_certificate(error: &dyn Error) -> bool {
    let mut below = error.source();
    while let Some(error) = below {
        if error.to_string().contains("certificate") {
            return true;
        }
        below = error.source();
    }
    false
}

/// Whether the server has said something that is no encryption, where there was
/// to be some.
fn is_about_encryption(error: &dyn Error) -> bool {
    let mut below = error.source();
    while let Some(error) = below {
        let kind = error.downcast_ref::<io::Error>().map(io::Error::kind);
        if kind == Some(io::ErrorKind::InvalidData) {
            return true;
        }
        below = error.source();
    }
    false
}

/// How long `Retry-After` asks to wait: it has seconds, or a date (RFC 9110,
/// section 10.2.3). What cannot be read asks for nothing more than usual.
fn asked_for(text: &str, now: u64) -> Duration {
    let until = || {
        OffsetDateTime::parse(text, &Rfc2822)
            .ok()?
            .unix_timestamp()
            .try_into()
            .ok()
    };
    let seconds = text.parse().ok();
    let seconds = seconds.or_else(|| until().map(|until: u64| until.saturating_sub(now)));
    Duration::from_secs(seconds.unwrap_or(0))
}

/// What an answer means for the message.
fn verdict(answer: &Response) -> Result<(), Failure> {
    let status = answer.status();
    if status.is_success() {
        return Ok(());
    }
    let number = status.as_u16();
    let may_work = matches!(
        status,
        StatusCode::REQUEST_TIMEOUT | StatusCode::TOO_EARLY | StatusCode::TOO_MANY_REQUESTS
    );
    if may_work || status.is_server_error() {
        let wait = answer.headers().get(RETRY_AFTER);
        let wait = wait.map(|wait| asked_for(wait.to_str().unwrap_or_default(), now()));
        let why = format!("it cannot take them at the moment (answer {number})");
        // Whoever says how long, or that there are too many, means all.
        if wait.is_some() || status == StatusCode::TOO_MANY_REQUESTS {
            return Err(Failure {
                why,
                then: Then::AllWait(wait.unwrap_or_default()),
            });
        }
        return Err(Failure::others_first(why));
    }
    Err(Failure::never(match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            format!("it does not take your sign-in (answer {number}) — check the password")
        }
        status if status.is_redirection() || status == StatusCode::NOT_FOUND => {
            format!("there is nothing at its address (answer {number}) — check the address")
        }
        _ => format!("it does not want it (answer {number})"),
    }))
}

impl Mail {
    fn letter(&self, message: &Message) -> Result<lettre::Message, lettre::error::Error> {
        let text = message.text.as_deref().unwrap_or_default();
        let title = message.title.as_deref().unwrap_or(text);
        // A subject is one line, and not a letter by itself.
        let words: Vec<&str> = title.split_whitespace().collect();
        let subject: String = words.join(" ").chars().take(120).collect();
        let mut body = text.to_owned();
        if let Some(link) = &message.click {
            body.push_str("\n\n");
            body.push_str(link);
        }
        // The same letter keeps its id when it is sent again.
        let id = format!("<{}@{}>", message.id, self.from.email.domain());
        MessageBuilder::new()
            .message_id(Some(id))
            .from(self.from.clone())
            .to(self.to.clone())
            // When it was written, which can be a while ago.
            .date(UNIX_EPOCH + Duration::from_secs(message.time.min(now())))
            .subject(subject)
            .header(ContentType::TEXT_PLAIN)
            .body(body)
    }

    /// A connection on which a letter can be sent: encrypted, and signed in.
    async fn connect(&self) -> Result<AsyncSmtpConnection, Failure> {
        let place = (self.server.as_str(), self.port);
        let hello = ClientId::default();
        let tls = (!self.starttls).then(|| self.tls.clone());
        // This limit is for each of its addresses.
        let limit = Some(self.patience / 2);
        let connection = AsyncSmtpConnection::connect_tokio1(place, limit, &hello, tls, None);
        let mut connection = connection.await.map_err(|error| no_connection(&error))?;
        if self.starttls {
            if !connection.can_starttls() {
                return Err(Failure::later(
                    "the mail server does not offer encryption here — `encryption: tls` or \
                     another `port` may be right",
                ));
            }
            let encrypted = connection.starttls(self.tls.clone(), &hello).await;
            encrypted.map_err(|error| no_connection(&error))?;
        }
        if let Some(sign_in) = &self.sign_in {
            let signed_in = connection.auth(DEFAULT_MECHANISMS, sign_in).await;
            signed_in.map_err(|error| {
                if error.is_client() {
                    Failure::later(
                        "the mail server knows no sign-in with a password here — another `port` \
                         may be right",
                    )
                } else {
                    no_connection(&error)
                }
            })?;
        }
        Ok(connection)
    }

    async fn send(
        &self,
        message: &Message,
        tries: u32,
        others_come: impl Future<Output = ()> + Send,
    ) -> Result<(), Failure> {
        let letter = self
            .letter(message)
            .map_err(|_| Failure::never("no letter can be made of it"))?;
        // Until here the server has not seen the letter, so nothing is about it.
        // There are servers that look up who is calling before they greet, and all
        // letters wait for that anyway.
        let connection = timeout(4 * self.patience, self.connect()).await;
        let mut connection = connection.unwrap_or_else(|_| {
            Err(Failure::later(if self.starttls {
                "the mail server does not answer — if that stays so, `encryption: tls` may be right"
            } else {
                "the mail server does not answer"
            }))
        })?;
        let (envelope, text) = (letter.envelope(), letter.formatted());
        let sent = connection.send(envelope, &text);
        match in_time(sent, self.patience, tries, others_come).await {
            Some(Ok(_)) => {
                // It has the letter, whatever it says now.
                let _ = timeout(GOODBYE, connection.abort()).await;
                Ok(())
            }
            Some(Err(error)) => Err(no_letter(&error)),
            None => Err(Failure::others_first(NO_ANSWER)),
        }
    }
}

/// `error` with the number the mail server has answered, if it has.
fn answer(error: &smtp::Error) -> String {
    let answer = error.status().map(|code| format!(" (answer {code})"));
    answer.unwrap_or_default()
}

/// The mail server will not take it: a password or an address is wrong.
fn refused(error: &smtp::Error) -> Failure {
    let answer = answer(error);
    Failure::never(format!(
        "the mail server does not take it{answer} — check the password and the addresses"
    ))
}

/// Why no letter can be sent at the moment.
fn no_connection(error: &smtp::Error) -> Failure {
    if error.is_permanent() {
        refused(error)
    } else if error.is_transient() {
        let answer = answer(error);
        Failure::later(format!(
            "the mail server takes nothing at the moment{answer}"
        ))
    } else if is_about_certificate(error) {
        Failure::later(NO_TRUST)
    } else if is_about_encryption(error) {
        Failure::later(
            "the mail server does not begin with this encryption — another `encryption` or \
             another `port` may be right",
        )
    } else {
        Failure::later("the mail server cannot be reached")
    }
}

/// Why this letter was not taken.
fn no_letter(error: &smtp::Error) -> Failure {
    if error.is_permanent() {
        refused(error)
    } else if error.is_transient() {
        let answer = answer(error);
        Failure::others_first(format!(
            "the mail server cannot take it at the moment{answer}"
        ))
    } else if error.is_client() {
        Failure::later("the mail server cannot write to such addresses — check `from` and `to`")
    } else {
        Failure::others_first(HANGS_UP)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::Instant;

    #[test]
    fn a_time_to_wait_is_seconds_or_a_date() {
        let now = 784_111_777; // Sun, 06 Nov 1994 08:49:37 GMT
        for (text, expected) in [
            ("120", 120),
            ("Sun, 06 Nov 1994 08:50:07 GMT", 30),
            ("Sun, 06 Nov 1994 08:49:07 GMT", 0),
            ("-5", 0),
            ("soon", 0),
            ("", 0),
        ] {
            let expected = Duration::from_secs(expected);
            assert_eq!(asked_for(text, now), expected, "{text}");
        }
    }

    #[test]
    fn a_server_has_more_time_each_time() {
        let seconds = Duration::from_secs;
        let given = [0, 1, 2, 3, 1000].map(|tries| patience_with(seconds(20), tries));
        assert_eq!(given, [20, 40, 80, 80, 80].map(seconds));
    }

    /// The clock of these tests goes on by itself when there is nothing to do, so
    /// the times are exact.
    #[tokio::test(start_paused = true)]
    async fn a_try_has_its_time_and_no_more() {
        let seconds = Duration::from_secs;
        // How long the server needs, how often it was tried, when somebody else
        // comes, and when the try is over and whether it has worked.
        for (needs, tries, others, over, works) in [
            (15, 0, 1000, 15, true),
            (56, 0, 1000, 20, false),
            (56, 1, 1000, 40, false),
            // So three copies are the most, unless something new comes.
            (56, 2, 1000, 56, true),
            (90, 2, 1000, 80, false),
            (90, 9, 1000, 80, false),
            (90, 2, 5, 20, false),
            (15, 2, 5, 15, true),
            (90, 2, 30, 30, false),
        ] {
            let began = Instant::now();
            let others = sleep(seconds(others));
            let done = in_time(sleep(seconds(needs)), seconds(20), tries, others).await;
            assert_eq!(done.is_some(), works, "{needs}, {tries}");
            let took = began.elapsed().as_secs_f64().round();
            assert!(
                (took - f64::from(over)).abs() < 0.5,
                "{needs}, {tries}: {took}"
            );
        }
    }
}
