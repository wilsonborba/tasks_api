use std::sync::Arc;

use tasks_api::core::{logs, settings::Settings};
use tasks_api::presentation::api::{AppState, router};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let settings = Settings::load();
    let logs_tx = logs::init(&settings);
    let bind_addr = settings.bind_addr();
    let state = Arc::new(AppState::new(settings, logs_tx));

    let listener = tokio::net::TcpListener::bind(&bind_addr).await?;
    logs::info("main", &format!("Tasks API listening on {bind_addr}"));

    axum::serve(listener, router(state))
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sigterm) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sigterm.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
    logs::info("main", "Shutdown signal received");
}
