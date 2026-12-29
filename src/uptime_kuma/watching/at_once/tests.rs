use lemonfiber_fixtures::http::Fake;
use lemonfiber_ports::service::{
    Failure, MonitorKind, Monitoring as _, Provision, Provisioned, Settling, ToldMonitor,
};
use serde_json::{json, Value};

use super::super::tests::{answered, asked_with, heartbeat, kuma, ours, sign_ins};
use super::worded;
use crate::socket::tests::{serving, Script};
use crate::uptime_kuma::UptimeKuma;

const GUARD: &str = "lemonfiber:job:guard";

const BACKUP: &str = "lemonfiber:job:backup";

const SONARR: &str = "lemonfiber:service:sonarr";

const TAGS: (&str, &str) = (
    "getTags",
    r#"43{id}[{"ok":true,"tags":[{"id":2,"name":"lemonfiber"}]}]"#,
);

const TAGGED: (&str, &str) = ("addMonitorTag", r#"43{id}[{"ok":true}]"#);

const DELETED: (&str, &str) = ("deleteMonitor", r#"43{id}[{"ok":true}]"#);

fn beat(tag: &str) -> Provision {
    Provision {
        tag: tag.to_owned(),
        ..heartbeat()
    }
}

fn held(tag: &str, id: &str) -> (String, Settling) {
    let provisioned = Provisioned {
        id: id.to_owned(),
        instead: None,
    };
    (tag.to_owned(), Settling::Held(provisioned))
}

fn gone(tag: &str) -> (String, Settling) {
    (tag.to_owned(), Settling::Gone)
}

fn refused(tag: &str, why: &str) -> (String, Settling) {
    let why = why.to_owned();
    (tag.to_owned(), Settling::Refused { why })
}

fn unread(tag: &str, why: &str) -> (String, Settling) {
    let why = why.to_owned();
    (tag.to_owned(), Settling::Unread { why })
}

async fn at_once(
    kuma: &UptimeKuma,
    provisions: &[Provision],
    retire: &[&str],
) -> Vec<(String, Settling)> {
    let retire: Vec<String> = retire.iter().map(|tag| (*tag).to_owned()).collect();
    kuma.provision_all(provisions, &retire)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|ToldMonitor { tag, came_to }| (tag, came_to))
        .collect()
}

/// The monitor `id` holding `tag` as a heartbeat's provision sets it.
fn as_told(id: u64, tag: &str) -> Value {
    let mut monitor = ours(id, tag, "push");
    if let Some(fields) = monitor.as_object_mut() {
        fields.insert("interval".to_owned(), json!(120));
        fields.insert("maxretries".to_owned(), json!(0));
    }
    monitor
}

#[tokio::test]
async fn every_monitor_is_held_and_retired_over_one_sign_in_and_one_as_told_is_left_alone() {
    let listed = json!({
        "4": as_told(4, GUARD),
        "5": ours(5, SONARR, "port"),
        "6": { "id": 6, "name": "mine", "type": "push", "pushToken": "", "tags": [] },
    });
    let script = answered(
        &listed,
        vec![
            TAGS,
            ("add", r#"43{id}[{"ok":true,"monitorID":8}]"#),
            TAGGED,
            DELETED,
        ],
    );
    let (base, packets) = serving(script).await;
    let came = at_once(
        &kuma(&base, Fake::silent()),
        &[beat(GUARD), beat(BACKUP)],
        &[SONARR, "lemonfiber:service:never"],
    )
    .await;

    assert_eq!(
        came,
        [
            held(BACKUP, "8"),
            held(GUARD, "4"),
            gone("lemonfiber:service:never"),
            gone(SONARR),
        ]
    );
    assert_eq!(sign_ins(&packets), ["login"]);
    assert!(asked_with(&packets, "editMonitor").is_empty());
    assert_eq!(asked_with(&packets, "add").len(), 1);
    assert_eq!(asked_with(&packets, "deleteMonitor"), [json!([5, false])]);
}

#[tokio::test]
async fn one_refused_is_answered_with_why_and_keeps_uptime_kuma_from_no_other() {
    let script = answered(
        &json!({ "4": ours(4, GUARD, "push"), "5": ours(5, SONARR, "port") }),
        vec![
            ("editMonitor", r#"43{id}[{"ok":false,"msg":"SQLITE_BUSY"}]"#),
            DELETED,
        ],
    );
    let (base, _) = serving(script).await;
    let docker = Provision {
        kind: MonitorKind::Docker,
        ..beat(BACKUP)
    };

    assert_eq!(
        at_once(
            &kuma(&base, Fake::silent()),
            &[beat(GUARD), docker, beat("sonarr")],
            &[SONARR, "router"],
        )
        .await,
        [
            refused(
                BACKUP,
                "Uptime Kuma here is given no Docker host, so it cannot watch a container"
            ),
            refused(GUARD, "Uptime Kuma refused editMonitor: SQLITE_BUSY"),
            gone(SONARR),
            refused("router", "router is not a tag of lemonfiber's"),
            refused("sonarr", "sonarr is not a tag of lemonfiber's"),
        ]
    );
}

#[tokio::test]
async fn nothing_more_is_asked_once_uptime_kuma_stops_answering() {
    let script = answered(
        &json!({ "4": ours(4, GUARD, "push"), "5": ours(5, SONARR, "port") }),
        vec![DELETED],
    );
    let (base, packets) = serving(script).await;

    assert_eq!(
        at_once(&kuma(&base, Fake::silent()), &[beat(GUARD)], &[SONARR]).await,
        [
            unread(
                GUARD,
                "Uptime Kuma did not answer over its Socket.IO connection as it does"
            ),
            unread(SONARR, "Uptime Kuma did not come to it in time"),
        ]
    );
    assert!(asked_with(&packets, "deleteMonitor").is_empty());
}

#[tokio::test]
async fn a_tag_named_twice_is_disallowed_and_uptime_kuma_not_asked() {
    let (base, packets) = serving(Script::default()).await;
    let kuma = kuma(&base, Fake::silent());

    for (provisions, retire) in [
        (vec![beat(GUARD), beat(GUARD)], Vec::new()),
        (vec![beat(GUARD)], vec![GUARD.to_owned()]),
        (Vec::new(), vec![GUARD.to_owned(), GUARD.to_owned()]),
    ] {
        assert!(matches!(
            kuma.provision_all(&provisions, &retire).await,
            Err(Failure::Disallowed { detail, .. })
                if detail == "lemonfiber:job:guard is named twice"
        ));
    }
    assert!(packets.lock().is_ok_and(|heard| heard.is_empty()));
}

#[tokio::test]
async fn an_uptime_kuma_nobody_signs_in_to_is_the_failure_of_the_whole_call() {
    let waiting = Script {
        answers: vec![("needSetup", "43{id}[true]".to_owned())],
        ..Script::default()
    };
    let (base, _) = serving(waiting).await;

    assert!(matches!(
        kuma(&base, Fake::silent())
            .provision_all(&[beat(GUARD)], &[])
            .await,
        Err(Failure::Unavailable { .. })
    ));
}

#[tokio::test(start_paused = true)]
async fn a_call_waiting_for_another_to_end_is_refused_before_the_core_stops_waiting() {
    let (base, packets) = serving(Script::default()).await;
    let kuma = kuma(&base, Fake::silent());
    let _changing = kuma.changing.lock().await;
    let began = tokio::time::Instant::now();

    let came = kuma.provision_all(&[beat(GUARD)], &[]).await;

    assert!(matches!(came, Err(Failure::Refused { detail, .. })
        if detail == "Uptime Kuma did not answer over its Socket.IO connection as it does"));
    assert!(began.elapsed() < lemonfiber_contract::capabilities::status::PROVISION_ALL_DEADLINE);
    assert!(packets.lock().is_ok_and(|heard| heard.is_empty()));
}

#[test]
fn a_failure_that_carries_no_detail_is_said_whole() {
    let why = Failure::Unavailable {
        service: "Uptime Kuma".to_owned(),
    };

    assert_eq!(worded(why), "Uptime Kuma is not answering");
}
