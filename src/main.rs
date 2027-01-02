//! The adapter's process: read the plugin's key, then answer the core until stopped.

use std::process::ExitCode;
use std::sync::Arc;

use lemonfiber_adapter_kit::credential::UpstreamAccount;
use lemonfiber_adapter_kit::web::Web;
use uptime_kuma_adapter::adapter::{kit, ADDRESS};
use uptime_kuma_adapter::uptime_kuma::{UptimeKuma, PATIENCE};

#[tokio::main]
async fn main() -> ExitCode {
    lemonfiber_adapter_kit::run(
        ADDRESS,
        std::env::args().skip(1),
        |said| eprintln!("uptime-kuma-adapter: {said}"),
        |settings, key| async move {
            let web = Web::new().map_err(|why| format!("no HTTP client could be made: {why}"))?;
            let uptime_kuma = UptimeKuma::new(
                Arc::new(web),
                settings.upstream,
                Arc::new(UpstreamAccount::in_directory(&settings.configuration)),
                PATIENCE,
                Arc::new(lemonfiber_random::Os),
            );
            Ok(kit(key, Arc::new(uptime_kuma)))
        },
    )
    .await
}
