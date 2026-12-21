use std::{env, io::IsTerminal as _, sync::Arc};

use clipsearch::{
    Config,
    routes::{AppState, router},
    twitch::Twitch,
};
use eyre::{Context as _, Result};
use tokio::signal::unix::{SignalKind, signal};
use tracing_subscriber::{
    EnvFilter,
    fmt::{Layer, time::LocalTime},
    layer::SubscriberExt as _,
    util::SubscriberInitExt as _,
};

#[tokio::main]
async fn main() -> Result<()> {
    setup_logging()?;

    let config: Config = envy::prefixed("CLIPSEARCH_")
        .from_env()
        .wrap_err("failed to load env config")?;

    let goatcounter_url = config.goatcounter_url().map(Arc::from);
    let public_url = config.public_url()?.map(Arc::new);
    let state = AppState {
        twitch: Arc::new(Twitch::new(
            config.twitch_client_id,
            config.twitch_client_secret,
        )?),
        max_clips: config.max_clips,
        goatcounter_url,
        public_url,
    };

    let listener = tokio::net::TcpListener::bind(&config.listen_addr).await?;
    tracing::info!("listening on http://{}", config.listen_addr);

    axum::serve(listener, router(state))
        .with_graceful_shutdown(shutdown())
        .await?;
    Ok(())
}

async fn shutdown() {
    let mut term = signal(SignalKind::terminate()).expect("a SIGTERM handler");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
    tracing::info!("shutdown");
}

/// Text with colors at a terminal, else one JSON object on each line.
fn setup_logging() -> Result<()> {
    let filter = EnvFilter::new(
        env::var(EnvFilter::DEFAULT_ENV)
            .as_deref()
            .unwrap_or("clipsearch=info"),
    );

    let terminal = std::io::stdout().is_terminal();
    let text = terminal.then(|| Layer::new().with_timer(LocalTime::rfc_3339()));
    let json = (!terminal).then(|| {
        Layer::new()
            .json()
            .flatten_event(true)
            .with_ansi(false)
            .with_timer(LocalTime::rfc_3339())
    });

    tracing_subscriber::registry()
        .with(filter)
        .with(text)
        .with(json)
        .try_init()?;
    Ok(())
}
