use std::{env, path::PathBuf, process::ExitCode};

use axum::{http::StatusCode, response::IntoResponse};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

mod api;
pub mod access;
mod git_http;
mod password;
pub mod db;
pub mod repos;
pub mod ssh;
#[cfg(test)]
mod test_util;
use api::*;
mod handlers;
use handlers::*;

#[tokio::main]
async fn start() -> anyhow::Result<()> {
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
                // axum logs rejections from built-in extractors with the `axum::rejection`
                // target, at `TRACE` level. `axum::rejection=trace` enables showing those events
                format!(
                    "{}=info",
                    // "{}=debug,tower_http=debug,axum::rejection=trace",
                    env!("CARGO_CRATE_NAME")
                )
                .into()
            }),
        )
        .with(
            tracing_subscriber::fmt::layer()
                .with_target(false)
                .with_thread_ids(false)
                .with_thread_names(false),
        )
        .init();

    let database_url = env::var("DATABASE_URL")
        .unwrap_or_else(|_| "sqlite://data/db.sqlite?mode=rwc".to_string());
    if rip_api::hook_secret().is_none() {
        tracing::warn!(
            "{} is not set: the git hooks cannot post commits",
            rip_api::HOOK_SECRET_ENV
        );
    }
    let state = AppState {
        db: db::connect(&database_url).await?,
        repos_root: rip_api::repos_root(),
        hook_secret: rip_api::hook_secret(),
    };

    // Volleyball-style request/response lines, see crates/rip_logger.
    let app = router()
        .nest(rip_api::API_PREFIX, api_handler())
        .layer(rip_logger::Volleyball::new())
        .with_state(state.clone());

    // Git over SSH, unless RIP_SSH_PORT is set but empty.
    let ssh_server = match rip_api::ssh_port() {
        Some(ssh_port) => {
            let host_key = ssh::load_or_create_host_key(&rip_api::ssh_host_key_path())?;
            let listener = tokio::net::TcpListener::bind(format!("0.0.0.0:{ssh_port}")).await?;
            tracing::info!("git over SSH on port {ssh_port}");
            Some(tokio::spawn(ssh::serve(state.db.clone(), listener, host_key)))
        }
        None => {
            tracing::info!("{} is empty: git over SSH is off", rip_api::SSH_PORT_ENV);
            None
        }
    };

    let port = rip_api::api_port();
    let listener = tokio::net::TcpListener::bind(format!("0.0.0.0:{}", port)).await?;
    match ssh_server {
        Some(ssh_server) => tokio::select! {
            result = axum::serve(listener, app) => result?,
            result = ssh_server => result??,
        },
        None => axum::serve(listener, app).await?,
    }

    Ok(())
}

/// Shared state handed to every handler via `axum::extract::State`.
#[derive(Clone)]
pub struct AppState {
    pub db: db::Db,
    /// Directory bare repositories are created under, see `rip_api::repos_root`.
    pub repos_root: PathBuf,
    /// Secret the git hooks must send to post commits, see `rip_api::HOOK_SECRET_ENV`.
    /// `None` refuses every commit.
    pub hook_secret: Option<String>,
}

/// Runs the server. A failure exits with a non-zero code, so a service manager
/// sees it.
pub fn main() -> ExitCode {
    match start() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("Error: {err:?}");
            ExitCode::FAILURE
        }
    }
}

#[derive(Debug)]
enum AppError {
    NotFound,
    DatabaseError,
}

impl IntoResponse for AppError {
    fn into_response(self) -> axum::response::Response {
        match self {
            AppError::NotFound => (StatusCode::NOT_FOUND, "Not found").into_response(),
            AppError::DatabaseError => {
                (StatusCode::INTERNAL_SERVER_ERROR, "Database error").into_response()
            }
        }
    }
}
