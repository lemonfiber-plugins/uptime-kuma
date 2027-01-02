//! Uptime Kuma, asked who holds its administrator and claimed with the one lemonfiber
//! minted. A fresh Uptime Kuma holds no account, and whoever first sets it up over its
//! Socket.IO connection makes the administrator.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use lemonfiber_adapter_kit::credential::AccountHolding;
use lemonfiber_adapter_kit::endpoint::Endpoint;
use lemonfiber_adapter_kit::guarding::own;
use lemonfiber_adapter_kit::presented;
use lemonfiber_adapter_kit::signing::{CountedBy, Held, Judged, Limits, Rate, Session, Signing};
use lemonfiber_contract::capabilities::owner::claim;
use lemonfiber_contract::Reasoned;
use lemonfiber_ports::http::{Http, Method, Request};
use lemonfiber_ports::random::Random;
use lemonfiber_ports::service::{Claim, Failure, Owner, Ownership, Unheld};
use serde_json::{json, Value};

use crate::socket::{Closed, Socket};

pub mod watching;

/// What every failure is blamed on.
pub const SERVICE: &str = "uptime-kuma";

/// How long one answer over the socket is waited for.
pub const PATIENCE: Duration = Duration::from_secs(10);

/// What Uptime Kuma answers anybody, once it has started.
const ENTRY: &str = "/api/entry-page";

const NEEDS_SETUP: &str = "needSetup";

const SETUP: &str = "setup";

const LOGIN: &str = "login";

/// Signs in with the token an earlier sign-in answered, which Uptime Kuma does not count
/// against the twenty sign-ins a minute it takes with a password.
const LOGIN_BY_TOKEN: &str = "loginByToken";

const NO_ADMIN: &str = "this adapter holds no administrator for Uptime Kuma";

const THEIRS: &str = "the administrator lemonfiber minted does not sign in to Uptime Kuma";

const REMEMBERED: &str = "Uptime Kuma refused the administrator this adapter holds earlier and was not asked again; enter the account it takes";

const SECOND_FACTOR: &str =
    "the administrator lemonfiber minted asks Uptime Kuma for a second factor";

/// What a refusal says where Uptime Kuma gives no reason for it.
const NO_REASON: &str = "no reason given";

/// What Uptime Kuma says to a password it takes for no administrator.
const TOO_WEAK: &str = "passwordTooWeak";

const CLAIMED_WITH_OWN_SECRET: &str =
    "Uptime Kuma is claimed with the administrator lemonfiber minted, which no outside service names";

/// Each operation of `owner.claim` this adapter refuses whatever is asked.
pub(crate) const WITHHELD: &[Reasoned] = &[
    Reasoned {
        operation: claim::claimed_by::OPERATION,
        why: CLAIMED_WITH_OWN_SECRET,
    },
    Reasoned {
        operation: claim::opt_out::OPERATION,
        why: CLAIMED_WITH_OWN_SECRET,
    },
];

/// What Uptime Kuma answers a name and password it holds no account for with.
const INCORRECT: &str = "authIncorrectCreds";

/// What Uptime Kuma answers a sign-in with once it took as many as it takes for now.
const TOO_OFTEN: &str = "Too frequently, try again later.";

/// How long Uptime Kuma counts a sign-in with a password for, good or wrong, everybody's
/// together.
const COUNTED_FOR: Duration = Duration::from_secs(60);

/// When Uptime Kuma takes no more sign-ins with a password: it bears twenty wrong ones, and
/// the adapter stays below five, since they shut out everybody.
const LIMITS: Limits = Limits {
    shuts_out_at: 5,
    counted_by: CountedBy::WhoeverAsks,
    counts_for: Some(Duration::from_secs(10 * 60)),
    forgets_once_taken: false,
    at_once: 1,
    shut_for: COUNTED_FOR,
    rates: &[Rate {
        sign_ins: 20,
        within: COUNTED_FOR,
    }],
};

/// Why the connection could not be signed in as the minted administrator.
enum Unsigned {
    /// Uptime Kuma does not answer yet.
    Settling,
    /// Uptime Kuma waits to be set up.
    Waiting,
    /// The minted administrator does not sign in.
    Theirs,
    /// The minted administrator did not sign in earlier, and was not presented again.
    Remembered,
    /// The minted administrator asks for a second factor.
    SecondFactor,
    /// Asking failed.
    Failed(Failure),
}

impl Unsigned {
    /// Why, in words.
    fn why(&self) -> String {
        match self {
            Self::Settling => own("Uptime Kuma is not answering yet"),
            Self::Waiting => own("Uptime Kuma waits to be set up"),
            Self::Theirs => own(THEIRS),
            Self::Remembered => own(REMEMBERED),
            Self::SecondFactor => own(SECOND_FACTOR),
            Self::Failed(failure) => failure.to_string(),
        }
    }

    /// The failure an operation that needs the signed-in connection answers.
    fn failure(self) -> Failure {
        match self {
            Self::Settling | Self::Waiting => Failure::Unavailable {
                service: SERVICE.to_owned(),
            },
            Self::Theirs | Self::Remembered | Self::SecondFactor => Failure::Unsupported {
                service: SERVICE.to_owned(),
                detail: self.why(),
                behind: None,
            },
            Self::Failed(failure) => failure,
        }
    }
}

/// A client for one Uptime Kuma, claimed as the administrator `account`
/// supplies.
pub struct UptimeKuma {
    endpoint: Endpoint,
    base: String,
    account: Arc<dyn AccountHolding>,
    patience: Duration,
    random: Arc<dyn Random>,
    signing: Signing,
    token: Session<String>,
    changing: tokio::sync::Mutex<watching::Unconfirmed>,
}

impl UptimeKuma {
    /// The Uptime Kuma reached at `base`, an `http://host:port` address, over `http` and
    /// its Socket.IO connection, claimed as the administrator `account`
    /// supplies, waiting at most `patience` for each answer over the socket, and drawing
    /// each heartbeat's push token from `random`.
    #[must_use]
    pub fn new(
        http: Arc<dyn Http>,
        base: impl Into<String>,
        account: Arc<dyn AccountHolding>,
        patience: Duration,
        random: Arc<dyn Random>,
    ) -> Self {
        let base = base.into();
        Self {
            endpoint: Endpoint::new(http, base.clone(), SERVICE),
            base,
            account,
            patience,
            random,
            signing: Signing::new(LIMITS),
            token: Session::default(),
            changing: tokio::sync::Mutex::default(),
        }
    }

    /// Whether Uptime Kuma answers its entry page, which it answers to anybody; where it does
    /// not answer, an account it refused may be presented to it again.
    pub async fn answers(&self) -> bool {
        self.endpoint
            .send(&Request {
                method: Method::Get,
                url: self.endpoint.url(ENTRY),
                headers: Vec::new(),
                body: None,
                pinned: None,
                deadline: Some(self.patience),
            })
            .await
            .inspect_err(|_| self.signing.away())
            .is_ok_and(|response| response.is_success())
    }

    fn minted(&self) -> Result<(String, String), Failure> {
        self.account
            .account()
            .map(|account| (account.username, account.password))
            .map_err(|_| self.endpoint.refused_itself(NO_ADMIN))
    }

    /// What answered at Uptime Kuma's address did not answer over its socket as it does.
    fn unanswered(&self) -> Failure {
        self.endpoint
            .refused_itself("Uptime Kuma did not answer over its Socket.IO connection as it does")
    }

    /// Whether Uptime Kuma still waits to be set up.
    async fn needs_setup(&self, socket: &mut Socket) -> Result<bool, Failure> {
        let said = socket
            .ask(NEEDS_SETUP, &[])
            .await
            .map_err(|_| self.unanswered())?;
        said.as_bool().ok_or_else(|| {
            self.endpoint
                .refused_itself("Uptime Kuma did not say whether it waits to be set up")
        })
    }

    /// `Ours` where the minted administrator signs in, and `Theirs` otherwise. An account
    /// that asks for a second factor signed in with the minted password is ours: only its
    /// holder could have turned that on.
    async fn held_by(&self, socket: &mut Socket) -> Result<Owner, Failure> {
        match self.sign_in(socket, true).await {
            Ok(()) | Err(Unsigned::SecondFactor) => Ok(Owner::Ours),
            Err(Unsigned::Theirs | Unsigned::Remembered) => Ok(Owner::Theirs),
            Err(unsigned) => Err(unsigned.failure()),
        }
    }

    /// Whether `token` signs `socket` in.
    async fn takes(&self, socket: &mut Socket, token: &str) -> Result<bool, Failure> {
        presented(token);
        let said = socket
            .ask(LOGIN_BY_TOKEN, &[Value::from(token)])
            .await
            .map_err(|_| self.unanswered())?;
        Ok(is_taken(&said))
    }

    /// Sign `socket` in as the minted administrator: by the token an earlier sign-in answered
    /// where it still holds, and otherwise by the name and password, once for all who ask at
    /// the same time. Uptime Kuma is asked whether it waits to be set up before the password is
    /// presented, unless it `is_set_up`.
    async fn sign_in(&self, socket: &mut Socket, is_set_up: bool) -> Result<(), Unsigned> {
        let (username, password) = self.minted().map_err(Unsigned::Failed)?;
        let account = [username.as_str(), password.as_str()];
        let mut refused: Option<String> = None;
        loop {
            let mut is_in = false;
            let opening = async {
                if !is_set_up && self.needs_setup(socket).await.map_err(Unsigned::Failed)? {
                    return Err(Unsigned::Waiting);
                }
                let token = self.by_password(socket, &username, &password).await?;
                is_in = true;
                Ok(token)
            };
            let token = self.token.open(&account, refused.as_ref(), opening).await?;
            if is_in || self.takes(socket, &token).await.map_err(Unsigned::Failed)? {
                return Ok(());
            }
            refused = Some(token);
        }
    }

    /// The token Uptime Kuma answers to the name and password, empty where it answers none,
    /// `socket` being signed in then. They are not presented where it refused them before.
    async fn by_password(
        &self,
        socket: &mut Socket,
        username: &str,
        password: &str,
    ) -> Result<String, Unsigned> {
        let asked = [json!({ "username": username, "password": password, "token": "" })];
        let presented = self
            .signing
            .presenting(&[username, password], socket.ask(LOGIN, &asked), |said| {
                said.as_ref().map_or(Judged::Away, judged)
            })
            .await;
        let said = match presented {
            Ok(said) => said.map_err(|_| Unsigned::Failed(self.unanswered()))?,
            Err(Held::Refused) => return Err(Unsigned::Remembered),
            Err(why) => return Err(Unsigned::Failed(self.endpoint.held(why))),
        };
        if is_taken(&said) {
            let token = said.get("token").and_then(Value::as_str);
            return Ok(token.unwrap_or_default().to_owned());
        }
        match judged(&said) {
            Judged::Taken => Err(Unsigned::SecondFactor),
            Judged::Refused => Err(Unsigned::Theirs),
            Judged::Shut | Judged::Away | Judged::Nothing => {
                Err(Unsigned::Failed(self.endpoint.refused_for(
                    "Uptime Kuma would not sign in the administrator",
                    reason_in(&said).unwrap_or(NO_REASON),
                    &[TOO_OFTEN, NO_REASON],
                )))
            }
        }
    }

    /// Who holds Uptime Kuma once it is claimed for the minted administrator where it
    /// waits to be set up.
    async fn claimed(&self) -> Result<Owner, Failure> {
        let Some(mut socket) = self.connected().await? else {
            return Ok(Owner::Settling);
        };
        if !self.needs_setup(&mut socket).await? {
            return self.held_by(&mut socket).await;
        }
        let (username, password) = self.minted()?;
        let said = socket
            .ask(
                SETUP,
                &[
                    Value::from(username.as_str()),
                    Value::from(password.as_str()),
                ],
            )
            .await
            .map_err(|_| self.unanswered())?;
        if said.get("ok").and_then(Value::as_bool) != Some(true) {
            if self.needs_setup(&mut socket).await? {
                return Err(self.endpoint.refused_for(
                    "Uptime Kuma would not take the administrator lemonfiber minted",
                    reason_in(&said).unwrap_or(NO_REASON),
                    &[TOO_WEAK, NO_REASON],
                ));
            }
            return self.held_by(&mut socket).await;
        }
        self.signing.given(&[&username, &password]);
        match self.held_by(&mut socket).await? {
            Owner::Ours => Ok(Owner::Ours),
            _ => Err(self.endpoint.refused_itself(
                "Uptime Kuma took the administrator lemonfiber minted and does not sign it in",
            )),
        }
    }

    /// The open connection, or nothing where Uptime Kuma does not answer yet.
    async fn connected(&self) -> Result<Option<Socket>, Failure> {
        match Socket::open(&self.base, self.patience).await {
            Ok(socket) => Ok(Some(socket)),
            Err(Closed::Unreachable) => Ok(None),
            Err(Closed::Unanswered) => Err(self.unanswered()),
        }
    }

    /// The connection signed in as the minted administrator, holding what Uptime Kuma
    /// emitted as it signed in: by the token an earlier sign-in answered where it still
    /// holds, and by the minted name and password otherwise.
    async fn signed_in(&self) -> Result<Socket, Unsigned> {
        let mut socket = match self.connected().await {
            Ok(Some(socket)) => socket,
            Ok(None) => return Err(Unsigned::Settling),
            Err(failure) => return Err(Unsigned::Failed(failure)),
        };
        self.sign_in(&mut socket, false).await?;
        Ok(socket)
    }
}

/// Whether `said`, an answer to a sign-in, takes it.
fn is_taken(said: &Value) -> bool {
    said.get("ok").and_then(Value::as_bool) == Some(true)
}

/// Why Uptime Kuma says in `said` that it refuses what was asked, where it does.
fn reason_in(said: &Value) -> Option<&str> {
    said.get("msg").and_then(Value::as_str)
}

/// What `said`, the answer to a sign-in with the name and password, says of them: they are
/// taken as well where a second factor is asked for.
fn judged(said: &Value) -> Judged {
    let is_asking = said.get("tokenRequired").and_then(Value::as_bool) == Some(true);
    if is_taken(said) || is_asking {
        return Judged::Taken;
    }
    match reason_in(said) {
        None | Some(INCORRECT) => Judged::Refused,
        Some(TOO_OFTEN) => Judged::Shut,
        Some(_) => Judged::Nothing,
    }
}

#[async_trait]
impl Ownership for UptimeKuma {
    async fn owner(&self) -> Result<Owner, Failure> {
        let Some(mut socket) = self.connected().await? else {
            return Ok(Owner::Settling);
        };
        if self.needs_setup(&mut socket).await? {
            return Ok(Owner::Open);
        }
        self.held_by(&mut socket).await
    }

    async fn claim(&self) -> Result<Claim, Failure> {
        self.claimed().await.map(Claim::Held)
    }

    async fn claimed_by(&self) -> Result<Option<String>, Failure> {
        Err(Failure::withheld())
    }

    async fn opt_out(&self) -> Result<Vec<Unheld>, Failure> {
        Err(Failure::withheld())
    }
}

#[cfg(test)]
mod tests;
