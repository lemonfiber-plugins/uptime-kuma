use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use lemonfiber_adapter_kit::credential::Account;
use lemonfiber_adapter_kit::testing::{answers_under_its_key_alone, asked, unborne, KEY};
use lemonfiber_adapter_kit::Kit;
use lemonfiber_contract::adapter::ready_path;
use lemonfiber_fixtures::http::{Answer, Fake};
use lemonfiber_fixtures::ports::Chance;

use super::{about, kit, ADDRESS, DIGEST, RELEASE, UPSTREAM};
use crate::uptime_kuma::UptimeKuma;

/// An address nothing answers at.
const NOWHERE: &str = "http://127.0.0.1:9";

fn in_front_of(fake: &Arc<Fake>, base: &str) -> Kit {
    let kuma = UptimeKuma::new(
        fake.clone(),
        base,
        Arc::new(Account {
            username: ('q'..='x').collect(),
            password: ('A'..='P').collect(),
        }),
        Duration::from_millis(300),
        Arc::new(Chance::cycling()),
    );
    kit(KEY.to_owned(), Arc::new(kuma))
}

/// What `operation` answers where nothing answers for Uptime Kuma.
async fn answered_alone(operation: &str) -> (StatusCode, Option<serde_json::Value>) {
    let router = in_front_of(&Fake::silent(), NOWHERE).router();
    let path = format!("/lemonfiber/{operation}");
    let (status, body) = asked(router, "POST", &path, Some(KEY), "{}").await;
    (status, serde_json::from_slice(&body).ok())
}

/// What the adapter in front of `fake` answers whether it is ready.
async fn readiness(fake: &Arc<Fake>) -> (StatusCode, Vec<u8>) {
    let router = in_front_of(fake, ADDRESS).router();
    asked(router, "GET", &ready_path(), Some(KEY), "").await
}

#[test]
fn it_speaks_the_claim_and_watch_contracts_and_names_the_release_its_recordings_were_taken_from() {
    let said = about();
    assert_eq!(said.speaks, ["owner.claim@1.2", "status.watch@1.2"]);
    assert_eq!(said.upstream, UPSTREAM);
    assert_eq!(
        said.releases
            .iter()
            .map(|release| (release.version.as_str(), release.digest.as_str()))
            .collect::<Vec<_>>(),
        [(RELEASE, DIGEST)]
    );
}

#[tokio::test]
async fn it_answers_every_operation_it_says_it_offers_and_no_other() {
    assert_eq!(
        unborne(&in_front_of(&Fake::silent(), NOWHERE), &[]).await,
        Vec::<String>::new()
    );
}

#[tokio::test]
async fn no_outside_account_holds_it_and_no_outside_service_keeps_its_data() {
    for operation in ["claimed_by", "opt_out"] {
        let (_, answer) = answered_alone(&format!("owner.claim/v1/{operation}")).await;
        assert_eq!(
            answer,
            Some(serde_json::json!({
                "type": "unsupported",
                "detail": "Uptime Kuma is claimed with the administrator lemonfiber minted, which no outside service names",
                "own_words": true,
            }))
        );
    }
}

#[tokio::test]
async fn it_answers_under_the_plugin_s_key_alone() {
    answers_under_its_key_alone(|| in_front_of(&Fake::silent(), ADDRESS).router(), &about()).await;
}

#[tokio::test]
async fn an_uptime_kuma_nothing_answers_at_is_settling() {
    assert_eq!(
        answered_alone("owner.claim/v1/owner").await,
        (StatusCode::OK, Some(serde_json::json!("settling")))
    );
}

#[tokio::test]
async fn the_watcher_is_answered_as_not_reachable_while_nothing_answers_for_uptime_kuma() {
    assert_eq!(
        answered_alone("status.watch/v1/reachable").await,
        (
            StatusCode::OK,
            Some(serde_json::json!({
                "reachable": false,
                "why": "Uptime Kuma is not answering yet"
            }))
        )
    );
}

#[tokio::test]
async fn it_is_ready_while_uptime_kuma_answers_its_entry_page() {
    let up = Fake::always(Answer::reply(200, "{}"));
    let (status, body) = readiness(&up).await;
    assert_eq!(
        (status, body.as_slice()),
        (StatusCode::OK, b"true".as_slice())
    );
    assert!(up
        .requests()
        .iter()
        .all(|asked| asked.url == "http://uptime-kuma:3001/api/entry-page"));
    for down in [Fake::silent(), Fake::always(Answer::reply(503, ""))] {
        let (status, body) = readiness(&down).await;
        assert_eq!(
            (status, body.as_slice()),
            (StatusCode::OK, b"false".as_slice())
        );
    }
}
