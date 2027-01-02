use std::sync::{Arc, Mutex, PoisonError};

use lemonfiber_adapter_kit::credential::{Account, AccountHolding};
use lemonfiber_fixtures::http::Fake;
use lemonfiber_fixtures::ports::Chance;
use lemonfiber_ports::service::{Failure, Monitoring as _, Owner, Ownership as _};

use super::{heard, kuma, script, OURS, QUICK, SET_UP, THEIRS, USERNAME};
use crate::socket::tests::{serving, Script};
use crate::uptime_kuma::{UptimeKuma, LIMITS};

/// How often the adapter is asked.
const ASKED: usize = 20;

const BY_TOKEN: (&str, &str) = ("loginByToken", r#"43{id}[{"ok":true}]"#);

/// How many sign-ins with a password `packets` holds.
fn sign_ins(packets: &Arc<Mutex<Vec<String>>>) -> usize {
    heard(packets)
        .iter()
        .filter(|packet| packet.contains(r#"["login","#))
        .count()
}

fn unsupported_saying<T>(outcome: Result<T, Failure>, said: &str) -> bool {
    matches!(outcome, Err(Failure::Unsupported { detail, .. }) if detail.contains(said))
}

#[tokio::test]
async fn an_account_uptime_kuma_refused_is_presented_once_however_often_it_is_asked_for() {
    let (base, packets) = serving(script(&[SET_UP, THEIRS])).await;
    let kuma = kuma(&base);
    for _ in 0..ASKED {
        assert_eq!(kuma.owner().await.ok(), Some(Owner::Theirs));
    }
    assert_eq!(sign_ins(&packets), 1);
}

#[tokio::test]
async fn a_refusal_from_memory_says_it_is_one_and_what_to_do() {
    let (base, _) = serving(script(&[SET_UP, THEIRS])).await;
    let kuma = kuma(&base);
    assert!(unsupported_saying(
        kuma.monitors().await,
        "does not sign in"
    ));
    assert!(unsupported_saying(
        kuma.monitors().await,
        "was not asked again; enter the account it takes"
    ));
}

#[tokio::test]
async fn an_uptime_kuma_away_time_and_again_is_not_shown_a_refused_account_as_often_as_it_bears() {
    let (base, packets) = serving(script(&[SET_UP, THEIRS])).await;
    let kuma = kuma(&base);
    for _ in 0..ASKED {
        assert_eq!(kuma.owner().await.ok(), Some(Owner::Theirs));
        assert!(!kuma.answers().await);
    }
    assert_eq!(
        sign_ins(&packets),
        usize::try_from(LIMITS.by_itself()).unwrap_or_default()
    );
}

#[tokio::test]
async fn an_uptime_kuma_that_takes_no_more_sign_ins_is_left_alone_and_refused_nobody() {
    let (base, packets) = serving(script(&[
        SET_UP,
        (
            "login",
            r#"43{id}[{"ok":false,"msg":"Too frequently, try again later."}]"#,
        ),
    ]))
    .await;
    let kuma = kuma(&base);
    assert!(matches!(
        kuma.owner().await,
        Err(Failure::Refused { detail, .. }) if detail.contains("Too frequently")
    ));
    for _ in 0..ASKED {
        assert!(matches!(
            kuma.owner().await,
            Err(Failure::Unavailable { .. })
        ));
    }
    assert_eq!(sign_ins(&packets), 1);
}

#[tokio::test]
async fn who_holds_it_is_asked_again_by_the_token_which_uptime_kuma_does_not_count() {
    let (base, packets) = serving(script(&[SET_UP, OURS, BY_TOKEN])).await;
    let kuma = kuma(&base);
    for _ in 0..ASKED {
        assert_eq!(kuma.owner().await.ok(), Some(Owner::Ours));
    }
    assert_eq!(sign_ins(&packets), 1);
}

#[tokio::test]
async fn questions_asked_at_once_share_one_sign_in() {
    let (base, packets) = serving(script(&[SET_UP, OURS, BY_TOKEN])).await;
    let kuma = kuma(&base);
    let (one, two, three) = tokio::join!(kuma.owner(), kuma.owner(), kuma.owner());
    for held in [one, two, three] {
        assert_eq!(held.ok(), Some(Owner::Ours));
    }
    assert_eq!(sign_ins(&packets), 1);
}

/// The last letter of the password Uptime Kuma refuses, and letters no other one holds.
const WRONG: (char, &str) = ('x', "uvwx");

/// An account that is written over, as the core writes over the one it handed out.
struct HandedOver(Mutex<Account>);

impl HandedOver {
    fn over(&self, last: char) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = holding(last);
    }
}

impl AccountHolding for HandedOver {
    fn account(&self) -> Result<Account, String> {
        Ok(self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone())
    }
}

/// The administrator with a password of the letters up to `last`.
fn holding(last: char) -> Account {
    Account {
        username: USERNAME.to_owned(),
        password: ('a'..=last).collect(),
    }
}

#[tokio::test]
async fn a_token_answers_for_no_account_but_the_one_it_was_answered_to() {
    let (base, packets) = serving(Script {
        refusing: Some(WRONG.1),
        ..script(&[SET_UP, OURS, BY_TOKEN])
    })
    .await;
    let held = Arc::new(HandedOver(Mutex::new(holding('h'))));
    let kuma = UptimeKuma::new(
        Fake::silent(),
        base,
        held.clone(),
        QUICK,
        Arc::new(Chance::cycling()),
    );
    for _ in 0..2 {
        assert_eq!(kuma.owner().await.ok(), Some(Owner::Ours));
    }
    for (last, owner) in [(WRONG.0, Owner::Theirs), ('p', Owner::Ours)] {
        held.over(last);
        assert_eq!(kuma.owner().await.ok(), Some(owner), "{last}");
    }
    assert_eq!(sign_ins(&packets), 3);
}
