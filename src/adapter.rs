//! What this adapter says it is, and the kit that serves its contract.

use std::sync::Arc;

use lemonfiber_adapter_kit::{Kit, Readiness};
use lemonfiber_contract::adapter::{About, Release, Statement};
use lemonfiber_contract::capabilities::{owner, status};
use lemonfiber_contract::Spoken;

use crate::uptime_kuma::{UptimeKuma, WITHHELD};

/// Where Uptime Kuma answers, by its service id and the port it listens on.
pub const ADDRESS: &str = "http://uptime-kuma:3001";

/// The upstream this adapter fronts, as its project names itself.
pub const UPSTREAM: &str = "Uptime Kuma";

include!(concat!(env!("OUT_DIR"), "/fronted.rs"));

/// The minor of `owner.claim` this adapter knows every operation and field up to.
const OWNER_CLAIM_MINOR: u32 = 2;

/// The minor of `status.watch` this adapter knows every operation and field up to.
const STATUS_WATCH_MINOR: u32 = 2;

/// Each contract this adapter speaks, without the operations it refuses whatever is asked.
const SPEAKS: &[Spoken] = &[
    owner::claim::speaking(OWNER_CLAIM_MINOR).without(WITHHELD),
    status::watch::speaking(STATUS_WATCH_MINOR),
];

/// What this adapter states of itself: what it speaks and offers, and the release it supports.
fn statement() -> Statement {
    Statement {
        speaks: SPEAKS,
        upstream: UPSTREAM,
        releases: vec![Release {
            version: RELEASE.to_owned(),
            digest: DIGEST.to_owned(),
        }],
    }
}

/// What this adapter says it is.
#[must_use]
pub fn about() -> About {
    statement().about()
}

/// The contracts, served from `uptime_kuma` under `key`, ready while it answers.
#[must_use]
pub fn kit(key: String, uptime_kuma: Arc<UptimeKuma>) -> Kit {
    let asked = Arc::clone(&uptime_kuma);
    let ready: Readiness = Arc::new(move || {
        let asked = Arc::clone(&asked);
        Box::pin(async move { asked.answers().await })
    });
    Kit::new(key, statement())
        .ready_when(ready)
        .serving(owner::claim::served(Arc::clone(&uptime_kuma)))
        .serving(status::watch::served(uptime_kuma))
}

#[cfg(test)]
mod tests;
