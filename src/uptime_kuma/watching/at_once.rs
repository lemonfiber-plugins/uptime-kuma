//! Every monitor held and retired over one connection signed in once.

use std::collections::BTreeMap;
use std::time::Duration;

use lemonfiber_contract::capabilities::status::PROVISION_ALL_DEADLINE;
use lemonfiber_ports::service::{Failure, Provision, Settling, ToldMonitor};
use serde_json::Value;
use tokio::time::Instant;

use super::{disallowed, listed, ours, shaping, Unconfirmed};
use crate::socket::Socket;
use crate::uptime_kuma::{Unsigned, UptimeKuma, PATIENCE};

/// How long Uptime Kuma is asked for before what is left is answered unread: what the call
/// is waited for, less carrying the answer.
const ASKED_WITHIN: Duration = PROVISION_ALL_DEADLINE.saturating_sub(Duration::from_secs(10));

const _: () = assert!(ASKED_WITHIN.as_secs() > PATIENCE.as_secs());

/// Why a monitor was not asked for once Uptime Kuma stopped answering or time ran out.
const NOT_REACHED: &str = "Uptime Kuma did not come to it in time";

/// What is asked of one tag.
enum Asked<'a> {
    Held(&'a Provision),
    Gone,
}

impl UptimeKuma {
    /// Every one of `provisions` held and none of `retire`, and what each came to.
    pub(super) async fn told_all(
        &self,
        provisions: &[Provision],
        retire: &[String],
    ) -> Result<Vec<ToldMonitor>, Failure> {
        let asked = named_once(provisions, retire)?;
        let until = Instant::now() + ASKED_WITHIN;
        let (mut unconfirmed, mut socket) = tokio::time::timeout_at(until, async {
            let unconfirmed = self.changing.lock().await;
            let socket = self.signed_in().await.map_err(Unsigned::failure)?;
            Ok::<_, Failure>((unconfirmed, socket))
        })
        .await
        .map_err(|_| self.unanswered())??;
        socket.end_at(until);
        let listed = listed(&socket);
        let mut came = Vec::new();
        for (tag, asked) in asked {
            let came_to = if socket.ended() {
                Settling::Unread {
                    why: NOT_REACHED.to_owned(),
                }
            } else {
                match self
                    .settled(&mut socket, (&listed, &mut unconfirmed), tag, &asked)
                    .await
                {
                    Ok(settled) => settled,
                    Err(failure) if socket.ended() => Settling::Unread {
                        why: worded(failure),
                    },
                    Err(failure) => Settling::Refused {
                        why: worded(failure),
                    },
                }
            };
            came.push(ToldMonitor {
                tag: tag.to_owned(),
                came_to,
            });
        }
        Ok(came)
    }

    /// What `asked` of `tag` came to.
    async fn settled(
        &self,
        socket: &mut Socket,
        (listed, unconfirmed): (&Value, &mut Unconfirmed),
        tag: &str,
        asked: &Asked<'_>,
    ) -> Result<Settling, Failure> {
        Ok(match asked {
            Asked::Held(provision) => {
                let shaped = shaping::shaped(provision).map_err(disallowed)?;
                Settling::Held(
                    self.held(socket, (listed, unconfirmed), tag, shaped)
                        .await?,
                )
            }
            Asked::Gone => {
                ours(tag)?;
                self.gone(socket, listed, tag).await?;
                Settling::Gone
            }
        })
    }
}

/// What is asked of each tag, by its tag.
///
/// # Errors
///
/// [`Failure::Disallowed`] where one is named twice.
fn named_once<'a>(
    provisions: &'a [Provision],
    retire: &'a [String],
) -> Result<BTreeMap<&'a str, Asked<'a>>, Failure> {
    let mut asked = BTreeMap::new();
    let held = provisions
        .iter()
        .map(|provision| (provision.tag.as_str(), Asked::Held(provision)));
    for (tag, what) in held.chain(retire.iter().map(|tag| (tag.as_str(), Asked::Gone))) {
        if asked.insert(tag, what).is_some() {
            return Err(disallowed(format!("{tag} is named twice")));
        }
    }
    Ok(asked)
}

/// What `why` says.
fn worded(why: Failure) -> String {
    match why {
        Failure::Refused { detail, .. } | Failure::Disallowed { detail, .. } => detail,
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests;
