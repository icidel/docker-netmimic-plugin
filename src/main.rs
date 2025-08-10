mod plugin;
mod state;

use hyper::service::{make_service_fn, service_fn};
use hyperlocal::UnixServerExt;
use log::{error, info};
use state::AppState;
use std::convert::Infallible;
use std::path::Path;
use std::sync::Arc;
use tokio::fs;

const SOCKET_PATH: &str = "/run/docker/plugins/netmimic.sock";
const DB_PATH: &str = "netmimic.db";

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    env_logger::init();

    let socket_path = Path::new(SOCKET_PATH);
    if let Some(parent_dir) = socket_path.parent() {
        if let Err(e) = fs::create_dir_all(parent_dir).await {
            error!(
                "Failed to create plugin directory: {}. Please run as root.",
                e
            );
        }
    }

    if fs::metadata(socket_path).await.is_ok() {
        if let Err(e) = fs::remove_file(socket_path).await {
            error!(
                "Failed to remove existing socket file: {}. Please check permissions.",
                e
            );
            return Err(e.into());
        }
    }

    let db = sled::open(DB_PATH)?;
    let state = Arc::new(AppState { db });

    let make_service = make_service_fn(move |_conn| {
        let state = state.clone();
        async move {
            Ok::<_, Infallible>(service_fn(move |req| {
                plugin::handle_request(req, state.clone())
            }))
        }
    });

    let server = hyper::Server::bind_unix(SOCKET_PATH)?;

    info!("Plugin server listening on {}", SOCKET_PATH);

    server.serve(make_service).await?;

    Ok(())
}
