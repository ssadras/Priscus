use anyhow::{Context, bail};
use lettre::message::{Mailbox, MultiPart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message as Email, Tokio1Executor};

use super::{BoxFuture, Channel, Message, SendError};
use crate::config::{Smtp, SmtpSecurity};

/// Email through any SMTP server, as `[smtp]` configures it.
pub struct SmtpChannel {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: Mailbox,
}

impl SmtpChannel {
    pub fn new(config: &Smtp) -> anyhow::Result<SmtpChannel> {
        let host = config.host.as_str();
        let builder = match config.security {
            SmtpSecurity::Tls => AsyncSmtpTransport::<Tokio1Executor>::relay(host),
            SmtpSecurity::Starttls => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(host),
            SmtpSecurity::None if matches!(host, "localhost" | "127.0.0.1" | "::1") => Ok(
                AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host),
            ),
            SmtpSecurity::None => bail!("smtp.security = \"none\" is only allowed for localhost"),
        }
        .with_context(|| format!("setting up SMTP for {host}"))?;
        let mut builder = builder.port(config.port);
        if let (Some(username), Some(password_file)) = (&config.username, &config.password_file) {
            let password = std::fs::read_to_string(password_file)
                .with_context(|| format!("reading {}", password_file.display()))?;
            builder = builder.credentials(Credentials::new(
                username.clone(),
                password.trim_end_matches(['\r', '\n']).to_owned(),
            ));
        }
        let from = config
            .from
            .parse()
            .with_context(|| format!("smtp.from {:?} is not an email address", config.from))?;
        Ok(SmtpChannel {
            transport: builder.build(),
            from,
        })
    }
}

impl Channel for SmtpChannel {
    fn id(&self) -> &'static str {
        "email"
    }

    fn send<'a>(
        &'a self,
        to: &'a str,
        message: &'a Message,
    ) -> BoxFuture<'a, Result<(), SendError>> {
        Box::pin(async move {
            let builder = Email::builder()
                .from(self.from.clone())
                .to(to
                    .parse()
                    .map_err(|e| SendError(format!("recipient {to:?}: {e}")))?)
                .subject(&message.subject);
            let email = match &message.html {
                Some(html) => builder.multipart(MultiPart::alternative_plain_html(
                    message.text.clone(),
                    html.clone(),
                )),
                None => builder.body(message.text.clone()),
            }
            .map_err(|e| SendError(format!("building the message: {e}")))?;
            self.transport
                .send(email)
                .await
                .map(drop)
                .map_err(|e| SendError(format!("SMTP: {e}")))
        })
    }
}
