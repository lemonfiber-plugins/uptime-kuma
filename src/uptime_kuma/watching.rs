//! Uptime Kuma as the outside watcher. Its monitors are read as it emits them to its
//! administrator, and lemonfiber's own are made, updated and removed over its Socket.IO
//! connection, each holding the Uptime Kuma tag `lemonfiber` with lemonfiber's tag as its
//! value. A monitor holding no such tag is never touched. A job checks in at its push
//! monitor's address.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::time::SystemTime;

use async_trait::async_trait;
use lemonfiber_adapter_kit::guarding::own;
use lemonfiber_contract::wire::UNREPEATED;
use lemonfiber_ports::http::{Method, Request};
use lemonfiber_ports::service::{
    Covers, Failure, Monitor, Monitoring, Provision, Provisioned, Reach, ToldMonitor,
};
use lemonfiber_ports::Instant;
use serde_json::{json, Map, Value};

use super::{reason_in, UptimeKuma, NO_REASON, SERVICE};
use crate::socket::Socket;

pub use self::unconfirmed::Unconfirmed;

mod at_once;
pub mod reading;
pub mod shaping;
mod unconfirmed;

const MONITOR_LIST: &str = "monitorList";

const HEARTBEAT_LIST: &str = "heartbeatList";

const ADD: &str = "add";

const EDIT: &str = "editMonitor";

const DELETE: &str = "deleteMonitor";

const GET_TAGS: &str = "getTags";

const ADD_TAG: &str = "addTag";

const ADD_MONITOR_TAG: &str = "addMonitorTag";

/// What Uptime Kuma says while its database is held by something else.
const BUSY: &str = "SQLITE_BUSY";

/// What Uptime Kuma says to a check-in for a monitor that is gone or paused.
const NOT_ACTIVE: &str = "Monitor not found or not active.";

/// The reasons Uptime Kuma gives that are passed on as they are.
const KNOWN: &[&str] = &[
    "Interval cannot be less than 20 seconds",
    "Permission denied.",
    "You do not own this monitor.",
    BUSY,
    NO_REASON,
];

/// The field holding a push monitor's token.
const PUSH_TOKEN: &str = "pushToken";

/// Where a push monitor takes a check-in, before its token.
const PUSH_PATH: &str = "/api/push/";

/// What a check-in says, after the token.
const CHECKED_IN: &str = "?status=up&msg=OK";

/// The colour the Uptime Kuma tag `lemonfiber` is made in, one of Uptime Kuma's own.
const TAG_COLOUR: &str = "#D97706";

/// The bytes a push token is drawn from, written as twice as many hexadecimal digits.
const TOKEN_BYTES: usize = 16;

#[async_trait]
impl Monitoring for UptimeKuma {
    async fn reachable(&self) -> Result<Reach, Failure> {
        Ok(match self.signed_in().await {
            Ok(_) => Reach {
                reachable: true,
                why: None,
            },
            Err(unsigned) => Reach {
                reachable: false,
                why: Some(unsigned.why()),
            },
        })
    }

    async fn monitors(&self) -> Result<Vec<Monitor>, Failure> {
        let socket = self.signed_in().await.map_err(super::Unsigned::failure)?;
        let mut beats = BTreeMap::new();
        for heard in socket.heard(HEARTBEAT_LIST) {
            if let [id, Value::Array(list), ..] = heard {
                let id = id.as_str().map_or_else(|| id.to_string(), str::to_owned);
                beats.insert(id, list.clone());
            }
        }
        Ok(reading::monitors(
            &listed(&socket),
            &beats,
            Instant::of(SystemTime::now()),
        ))
    }

    async fn provision(&self, provision: &Provision) -> Result<Provisioned, Failure> {
        let shaped = shaping::shaped(provision).map_err(disallowed)?;
        let mut unconfirmed = self.changing.lock().await;
        let mut socket = self.signed_in().await.map_err(super::Unsigned::failure)?;
        let listed = listed(&socket);
        let among = (&listed, &mut *unconfirmed);
        self.held(&mut socket, among, &provision.tag, shaped).await
    }

    async fn check_in(&self, tag: &str) -> Result<(), Failure> {
        ours(tag)?;
        let socket = self.signed_in().await.map_err(super::Unsigned::failure)?;
        let token = holding(&listed(&socket), tag)
            .into_iter()
            .filter(|monitor| monitor.get("type").and_then(Value::as_str) == Some(shaping::PUSH))
            .find_map(|monitor| {
                monitor
                    .get(PUSH_TOKEN)
                    .and_then(Value::as_str)
                    .filter(|token| !token.is_empty())
                    .map(str::to_owned)
            })
            .ok_or_else(|| self.endpoint.refused_itself("no heartbeat holds the tag"))?;
        let response = self
            .endpoint
            .send(&Request {
                method: Method::Get,
                url: self
                    .endpoint
                    .url(&format!("{PUSH_PATH}{token}{CHECKED_IN}")),
                headers: Vec::new(),
                body: None,
                pinned: None,
                deadline: Some(self.patience),
            })
            .await?;
        if response.is_success() {
            return Ok(());
        }
        let said = serde_json::from_str::<Value>(&response.body).unwrap_or_default();
        Err(self.endpoint.refused_for(
            "Uptime Kuma did not take the check-in",
            reason_in(&said).unwrap_or(NO_REASON),
            &[NOT_ACTIVE, BUSY, NO_REASON],
        ))
    }

    async fn retire(&self, tag: &str) -> Result<(), Failure> {
        ours(tag)?;
        let _changing = self.changing.lock().await;
        let mut socket = self.signed_in().await.map_err(super::Unsigned::failure)?;
        let listed = listed(&socket);
        self.gone(&mut socket, &listed, tag).await
    }

    async fn provision_all(
        &self,
        provisions: &[Provision],
        retire: &[String],
    ) -> Result<Vec<ToldMonitor>, Failure> {
        self.told_all(provisions, retire).await
    }
}

impl UptimeKuma {
    /// The monitor of those `listed` that holds `tag` with `shaped` set on it, made where
    /// none does, and any other holding it removed. One Uptime Kuma made without saying so
    /// is tagged and holds it too.
    async fn held(
        &self,
        socket: &mut Socket,
        (listed, unconfirmed): (&Value, &mut Unconfirmed),
        tag: &str,
        shaped: Map<String, Value>,
    ) -> Result<Provisioned, Failure> {
        let mut holding = holding(listed, tag);
        if let Some((id, ours)) = unconfirmed.among(listed, tag) {
            let tag_id = self.tag_id(socket).await?;
            self.tagged(socket, tag_id, id, tag).await?;
            unconfirmed.settled(tag);
            holding.push(ours);
        }
        let id = if let Some((kept, more)) = holding.split_first() {
            let id = self.edited(socket, kept, shaped).await?;
            for extra in more {
                self.deleted(socket, extra).await?;
            }
            id
        } else {
            unconfirmed.making(tag, listed, &shaped);
            let id = self.made(socket, tag, shaped).await?;
            unconfirmed.settled(tag);
            id
        };
        Ok(Provisioned {
            id: id.to_string(),
            instead: None,
        })
    }

    /// Every monitor of those `listed` that holds `tag` removed.
    async fn gone(&self, socket: &mut Socket, listed: &Value, tag: &str) -> Result<(), Failure> {
        for monitor in holding(listed, tag) {
            self.deleted(socket, &monitor).await?;
        }
        Ok(())
    }

    /// The monitor `kept` with `shaped` set on it, its push token kept where it holds one,
    /// and left alone where it holds all of that already; its id.
    async fn edited(
        &self,
        socket: &mut Socket,
        kept: &Value,
        shaped: Map<String, Value>,
    ) -> Result<u64, Failure> {
        let mut monitor = kept.as_object().cloned().unwrap_or_default();
        let token = monitor
            .get(PUSH_TOKEN)
            .and_then(Value::as_str)
            .filter(|token| !token.is_empty())
            .map(str::to_owned);
        monitor.extend(shaped);
        self.pushed(&mut monitor, token)?;
        let same = kept.as_object() == Some(&monitor);
        if let Some(id) = kept.get("id").and_then(Value::as_u64).filter(|_| same) {
            return Ok(id);
        }
        let said = self.asked(socket, EDIT, &[Value::Object(monitor)]).await?;
        id_in(&said).ok_or_else(|| {
            self.endpoint
                .refused_itself("Uptime Kuma did not say which monitor it saved")
        })
    }

    /// A monitor made with `shaped` set on it, named and tagged `tag`; its id. One whose
    /// tag is refused is removed again, so no monitor is left that nothing pairs; one
    /// Uptime Kuma went silent over is left for the next call to find.
    async fn made(
        &self,
        socket: &mut Socket,
        tag: &str,
        shaped: Map<String, Value>,
    ) -> Result<u64, Failure> {
        let tag_id = self.tag_id(socket).await?;
        let mut monitor = shaping::fresh(tag);
        monitor.extend(shaped);
        self.pushed(&mut monitor, None)?;
        let said = self.asked(socket, ADD, &[Value::Object(monitor)]).await?;
        let id = id_in(&said).ok_or_else(|| {
            self.endpoint
                .refused_itself("Uptime Kuma did not say which monitor it made")
        })?;
        if let Err(failure) = self.tagged(socket, tag_id, id, tag).await {
            if !socket.ended() {
                let _ = self
                    .asked(socket, DELETE, &[Value::from(id), Value::from(false)])
                    .await;
            }
            return Err(failure);
        }
        Ok(id)
    }

    /// The monitor `id` tagged `tag`, under the Uptime Kuma tag `tag_id`.
    async fn tagged(
        &self,
        socket: &mut Socket,
        tag_id: u64,
        id: u64,
        tag: &str,
    ) -> Result<(), Failure> {
        let tagging = [Value::from(tag_id), Value::from(id), Value::from(tag)];
        self.asked(socket, ADD_MONITOR_TAG, &tagging)
            .await
            .map(drop)
    }

    /// The monitor `monitor` removed.
    async fn deleted(&self, socket: &mut Socket, monitor: &Value) -> Result<(), Failure> {
        let id = monitor.get("id").cloned().unwrap_or(Value::Null);
        self.asked(socket, DELETE, &[id, Value::from(false)])
            .await
            .map(drop)
    }

    /// The id of the Uptime Kuma tag `lemonfiber`, made where Uptime Kuma holds none.
    async fn tag_id(&self, socket: &mut Socket) -> Result<u64, Failure> {
        let said = self.asked(socket, GET_TAGS, &[]).await?;
        let held = said
            .get("tags")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find(|tag| tag.get("name").and_then(Value::as_str) == Some(reading::tag_name()))
            .and_then(|tag| tag.get("id").and_then(Value::as_u64));
        if let Some(id) = held {
            return Ok(id);
        }
        let said = self
            .asked(
                socket,
                ADD_TAG,
                &[json!({ "name": reading::tag_name(), "color": TAG_COLOUR })],
            )
            .await?;
        said.get("tag")
            .and_then(|tag| tag.get("id"))
            .and_then(Value::as_u64)
            .ok_or_else(|| {
                self.endpoint
                    .refused_itself("Uptime Kuma did not say which tag it made")
            })
    }

    /// `monitor` holding `token`, or one freshly drawn, where it is a push monitor, and no
    /// push token where it is not, so no address takes a check-in for a check.
    fn pushed(
        &self,
        monitor: &mut Map<String, Value>,
        token: Option<String>,
    ) -> Result<(), Failure> {
        if monitor.get("type").and_then(Value::as_str) != Some(shaping::PUSH) {
            monitor.insert(PUSH_TOKEN.to_owned(), Value::Null);
            return Ok(());
        }
        let token = match token {
            Some(token) => token,
            None => self
                .random
                .bytes(TOKEN_BYTES)
                .filter(|bytes| bytes.len() == TOKEN_BYTES)
                .map(|bytes| {
                    bytes.iter().fold(String::new(), |mut token, byte| {
                        let _ = write!(token, "{byte:02x}");
                        token
                    })
                })
                .ok_or_else(|| {
                    self.endpoint
                        .refused_itself("no unpredictable bytes could be drawn for a push token")
                })?,
        };
        monitor.insert(PUSH_TOKEN.to_owned(), Value::from(token));
        Ok(())
    }

    /// What Uptime Kuma acknowledged `event` with, where it says it did it.
    async fn asked(
        &self,
        socket: &mut Socket,
        event: &'static str,
        arguments: &[Value],
    ) -> Result<Value, Failure> {
        let said = socket
            .ask(event, arguments)
            .await
            .map_err(|_| self.unanswered())?;
        if said.get("ok").and_then(Value::as_bool) == Some(true) {
            return Ok(said);
        }
        let reason = reason_in(&said).unwrap_or(NO_REASON);
        let known = KNOWN
            .iter()
            .find(|known| reason.contains(**known))
            .copied()
            .unwrap_or(UNREPEATED);
        Err(self
            .endpoint
            .refused_in_parts(&["Uptime Kuma refused ", event, ": ", known]))
    }
}

/// The list of monitors Uptime Kuma emitted last as the connection signed in, keyed by id.
fn listed(socket: &Socket) -> Value {
    socket
        .heard(MONITOR_LIST)
        .last()
        .and_then(<[Value]>::first)
        .cloned()
        .unwrap_or(Value::Null)
}

/// Every monitor in `listed` holding `tag`, by its id.
fn holding(listed: &Value, tag: &str) -> Vec<Value> {
    let mut holding: Vec<&Value> = listed
        .as_object()
        .into_iter()
        .flat_map(|listed| listed.values())
        .filter(|monitor| reading::tagged(monitor) == Some(tag))
        .collect();
    holding.sort_by_key(|monitor| monitor.get("id").and_then(Value::as_u64));
    holding.into_iter().cloned().collect()
}

/// The monitor id an acknowledgement names.
fn id_in(said: &Value) -> Option<u64> {
    said.get("monitorID").and_then(Value::as_u64)
}

/// Nothing where `tag` is one of lemonfiber's, and why it is not touched otherwise.
fn ours(tag: &str) -> Result<(), Failure> {
    match Covers::read(tag) {
        Some(_) => Ok(()),
        None => Err(disallowed(shaping::NOT_OURS)),
    }
}

/// A provision or a tag refused for `why`, which asking again is refused for too.
fn disallowed(why: &'static str) -> Failure {
    Failure::Disallowed {
        service: SERVICE.to_owned(),
        detail: own(why),
    }
}

#[cfg(test)]
mod tests;
