//! Monitors Uptime Kuma was asked to make and did not say it made. One it makes later
//! carries no tag, since Uptime Kuma tags a monitor only once it is made. It is known by
//! its name, an id Uptime Kuma did not hold before, and every setting that was asked for;
//! one that differs in any of these is not claimed.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use super::reading;

/// Each making Uptime Kuma did not confirm, by the tag it was for, which is the name it
/// was asked for under.
#[derive(Debug, Default)]
pub struct Unconfirmed(BTreeMap<String, Making>);

/// One making asked for.
#[derive(Debug)]
struct Making {
    /// The ids Uptime Kuma held as it was asked for.
    there: BTreeSet<u64>,
    /// What the monitor was asked to be.
    shaped: Map<String, Value>,
}

impl Unconfirmed {
    /// A monitor for `tag` is asked for with `shaped` set on it, beside those `listed`.
    pub(super) fn making(&mut self, tag: &str, listed: &Value, shaped: &Map<String, Value>) {
        let there = each(listed).filter_map(id).collect();
        let shaped = shaped.clone();
        self.0.insert(tag.to_owned(), Making { there, shaped });
    }

    /// The monitor in `listed` made for `tag` without Uptime Kuma saying so, with its id:
    /// none where more than one could be it.
    pub(super) fn among(&self, listed: &Value, tag: &str) -> Option<(u64, Value)> {
        let making = self.0.get(tag)?;
        let mut made = each(listed)
            .filter(|monitor| monitor.get("name").and_then(Value::as_str) == Some(tag))
            .filter(|monitor| reading::tagged(monitor).is_none())
            .filter(|monitor| as_asked(monitor, &making.shaped))
            .filter_map(|monitor| Some((id(monitor)?, monitor.clone())))
            .filter(|(id, _)| !making.there.contains(id));
        let one = made.next()?;
        made.next().is_none().then_some(one)
    }

    /// No making for `tag` is left unconfirmed.
    pub(super) fn settled(&mut self, tag: &str) {
        self.0.remove(tag);
    }
}

/// Whether `monitor` holds everything of `shaped`.
fn as_asked(monitor: &Value, shaped: &Map<String, Value>) -> bool {
    shaped
        .iter()
        .all(|(field, asked)| monitor.get(field) == Some(asked))
}

/// Every monitor in `listed`.
fn each(listed: &Value) -> impl Iterator<Item = &Value> {
    listed
        .as_object()
        .into_iter()
        .flat_map(|listed| listed.values())
}

fn id(monitor: &Value) -> Option<u64> {
    monitor.get("id").and_then(Value::as_u64)
}

#[cfg(test)]
mod tests;
