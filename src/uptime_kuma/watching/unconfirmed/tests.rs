use lemonfiber_fixtures::http::Fake;
use lemonfiber_ports::service::{MonitorKind, Monitoring as _, Provision};
use serde_json::{json, Map, Value};

use super::super::shaping::shaped;
use super::super::tests::{answered, asked_with, heartbeat, kuma, ours, script, signed_in};
use super::Unconfirmed;
use crate::socket::tests::{serving, Script};

const TAG: &str = "lemonfiber:job:guard";

const TAGS: &str = r#"43{id}[{"ok":true,"tags":[{"id":2,"name":"lemonfiber"}]}]"#;

const DONE: &str = r#"43{id}[{"ok":true}]"#;

fn asked() -> Map<String, Value> {
    shaped(&heartbeat()).unwrap_or_default()
}

/// The monitor `id` as Uptime Kuma lists the one asked for, untagged, with `changed` in
/// place of what was asked.
fn untagged(id: u64, changed: &[(&str, Value)]) -> Value {
    let mut monitor = Map::from_iter([
        ("id".to_owned(), json!(id)),
        ("name".to_owned(), json!(TAG)),
        ("pushToken".to_owned(), json!("drawn")),
        ("tags".to_owned(), json!([])),
    ]);
    monitor.extend(asked());
    monitor.extend(
        changed
            .iter()
            .map(|(field, value)| ((*field).to_owned(), value.clone())),
    );
    Value::Object(monitor)
}

#[test]
fn only_a_monitor_new_since_and_exactly_as_asked_is_the_one_that_went_unconfirmed() {
    let mut unconfirmed = Unconfirmed::default();
    let found = |unconfirmed: &Unconfirmed, listed: &Value| {
        unconfirmed.among(listed, TAG).map(|(id, _)| id)
    };
    let it = json!({ "4": untagged(4, &[]) });
    assert_eq!(found(&unconfirmed, &it), None);

    unconfirmed.making(TAG, &json!({ "3": untagged(3, &[]) }), &asked());
    assert_eq!(found(&unconfirmed, &it), Some(4));
    for other in [
        json!({ "3": untagged(3, &[]) }),
        json!({ "4": untagged(4, &[("name", json!("mine"))]) }),
        json!({ "4": untagged(4, &[("type", json!("http"))]) }),
        json!({ "4": untagged(4, &[("interval", json!(61))]) }),
        json!({ "4": ours(4, TAG, "push") }),
        json!({ "4": untagged(4, &[]), "5": untagged(5, &[]) }),
    ] {
        assert_eq!(found(&unconfirmed, &other), None, "{other}");
    }

    unconfirmed.settled(TAG);
    assert_eq!(found(&unconfirmed, &it), None);
}

/// Uptime Kuma holding `listed`, answering every other ask, and signing in by token.
fn back(listed: &Value) -> Script {
    script(vec![
        ("loginByToken", signed_in(listed, &[])),
        ("getTags", TAGS.to_owned()),
        ("add", r#"43{id}[{"ok":true,"monitorID":9}]"#.to_owned()),
        ("addMonitorTag", DONE.to_owned()),
        (
            "editMonitor",
            r#"43{id}[{"ok":true,"monitorID":8}]"#.to_owned(),
        ),
        ("deleteMonitor", DONE.to_owned()),
    ])
}

/// What `provision` was held as once Uptime Kuma, which stopped answering as it was told
/// `first`, holds `listed`, and each of what it was asked: monitors made, tagged, saved
/// and removed.
async fn after_silence(
    first: &Provision,
    listed: &Value,
    provision: &Provision,
) -> (Option<String>, [Vec<Value>; 4]) {
    let silent = answered(&json!({}), vec![("getTags", TAGS)]);
    let (base, _) = serving(silent).await;
    let mut kuma = kuma(&base, Fake::silent());
    assert!(kuma.provision(first).await.is_err());

    let (base, packets) = serving(back(listed)).await;
    kuma.base = base;
    let held = kuma.provision(provision).await.ok().map(|held| held.id);
    let asked = ["add", "addMonitorTag", "editMonitor", "deleteMonitor"]
        .map(|event| asked_with(&packets, event));
    (held, asked)
}

#[tokio::test]
async fn a_monitor_made_without_saying_so_is_tagged_and_held() {
    let listed = json!({ "8": untagged(8, &[]) });
    let tagged = vec![json!([2, 8, TAG])];

    let (held, asked) = after_silence(&heartbeat(), &listed, &heartbeat()).await;
    assert_eq!(held.as_deref(), Some("8"));
    assert_eq!(asked, [vec![], tagged.clone(), vec![], vec![]]);

    let changed = Provision {
        every_s: 300,
        ..heartbeat()
    };
    let (held, [made, tags, saved, removed]) = after_silence(&heartbeat(), &listed, &changed).await;
    assert_eq!(held.as_deref(), Some("8"));
    assert_eq!((made, tags, removed), (vec![], tagged, vec![]));
    assert_eq!(saved.len(), 1);
}

#[tokio::test]
async fn one_that_differs_is_left_alone_and_another_made() {
    let listed = json!({ "8": untagged(8, &[("interval", json!(61))]) });
    let port = Provision {
        kind: MonitorKind::Port,
        target: "sonarr:8989".to_owned(),
        ..heartbeat()
    };

    for provision in [heartbeat(), port] {
        let (held, [made, tags, saved, removed]) =
            after_silence(&provision, &listed, &provision).await;
        assert_eq!(held.as_deref(), Some("9"));
        assert_eq!(made.len(), 1);
        assert_eq!(tags, [json!([2, 9, TAG])]);
        assert_eq!((saved, removed), (vec![], vec![]));
    }
}
