// SPDX-License-Identifier: Apache-2.0
//! Handing one message to a server of somebody else.

use crate::runtime::message::Message;
use crate::runtime::settings::{Kind, Way};
use lettre::message::header::ContentType;
use lettre::message::{Mailbox, MessageBuilder};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Certificate as MailCertificate, Tls, TlsParameters};
use lettre::{AsyncSmtpTransport, AsyncTransport, Tokio1Executor};
use reqwest::header::RETRY_AFTER;
use reqwest::redirect::Policy;
use reqwest::{Certificate, Client, RequestBuilder, Response, StatusCode};
use serde_json::json;
use std::time::Duration;

/// Why a message was not taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// For a person, as the end of a sentence.
    pub why: String,
    /// How long to wait at least before the next attempt. `None` if there is
    /// to be none.
    pub wait: Option<Duration>,
}

impl Failure {
    /// Something that may work in a moment.
    pub fn later(why: impl Into<String>) -> Self {
        Self {
            why: why.into(),
            wait: Some(Duration::ZERO),
        }
    }

    /// Something that will never work as it is.
    fn never(why: impl Into<String>) -> Self {
        Self {
            why: why.into(),
            wait: None,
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

pub struct Mail {
    server: AsyncSmtpTransport<Tokio1Executor>,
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
                let mut transport =
                    AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(server.clone())
                        .port(*port)
                        .timeout(Some(patience))
                        .tls(if *starttls {
                            Tls::Required(tls)
                        } else {
                            Tls::Wrapper(tls)
                        });
                if let (Some(user), Some(password)) = (user, &way.secret) {
                    let sign_in = Credentials::new(user.clone(), password.clone());
                    transport = transport.credentials(sign_in);
                }
                let mailbox = |text: &str| {
                    text.parse::<Mailbox>()
                        .map_err(|_| format!("`{text}` is no e-mail address"))
                };
                Ok(Self::Mail(Box::new(Mail {
                    server: transport.build(),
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
            address: address.to_owned(),
            token: None,
            form: Form::WakeUp,
        }))
    }

    /// Hand `message` over. It has been taken when this returns.
    pub async fn send(&self, message: &Message) -> Result<(), Failure> {
        match self {
            Self::Web(web) => web.send(message).await,
            Self::Mail(mail) => mail.send(message).await,
        }
    }
}

fn no_certificate(error: impl std::fmt::Display) -> String {
    format!("its certificate is none ({error})")
}

fn client(patience: Duration, certificate: Option<&[u8]>) -> Result<Client, String> {
    let mut client = Client::builder()
        .user_agent("cave-home")
        .timeout(patience)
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

    async fn send(&self, message: &Message) -> Result<(), Failure> {
        match self.request(message).send().await {
            Ok(answer) => verdict(&answer),
            Err(error) if error.is_timeout() => Err(Failure::later("it does not answer")),
            Err(error) if error.is_builder() => {
                Err(Failure::never("its password or its address cannot be sent"))
            }
            Err(_) => Err(Failure::later("it cannot be reached")),
        }
    }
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
        let wait = wait.and_then(|wait| wait.to_str().ok()?.parse().ok());
        return Err(Failure {
            wait: Some(Duration::from_secs(wait.unwrap_or(0))),
            ..Failure::later(format!(
                "it cannot take them at the moment (answer {number})"
            ))
        });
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
            .subject(subject)
            .header(ContentType::TEXT_PLAIN)
            .body(body)
    }

    async fn send(&self, message: &Message) -> Result<(), Failure> {
        let letter = self
            .letter(message)
            .map_err(|_| Failure::never("no letter can be made of it"))?;
        let Err(error) = self.server.send(letter).await else {
            return Ok(());
        };
        let answer = error.status().map(|code| format!(" (answer {code})"));
        let answer = answer.unwrap_or_default();
        Err(if error.is_permanent() {
            Failure::never(format!(
                "the mail server does not take it{answer} — check the password and the addresses"
            ))
        } else if error.is_transient() {
            Failure::later(format!(
                "the mail server cannot take it at the moment{answer}"
            ))
        } else if error.is_timeout() {
            Failure::later("the mail server does not answer")
        } else if error.is_tls() {
            Failure::later("the certificate of the mail server is not one to trust")
        } else {
            Failure::later("the mail server cannot be reached")
        })
    }
}
