use crate::state::AppState;
use hyper::{Body, Request, Response, StatusCode};
use log::{error, info};
use serde::{Deserialize, Serialize};
use std::convert::Infallible;
use std::sync::Arc;
use tokio_tun::TunBuilder;

#[derive(Serialize)]
struct ActivateResponse {
    #[serde(rename = "Implements")]
    implements: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct CreateNetworkRequest {
    network_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct DeleteNetworkRequest {
    network_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct JoinRequest {
    network_id: String,
    endpoint_id: String,
}

fn error_response(msg: &str) -> Result<Response<Body>, Infallible> {
    let err_resp = serde_json::json!({ "Err": msg });
    let response = Response::builder()
        .status(StatusCode::INTERNAL_SERVER_ERROR)
        .header("Content-Type", "application/vnd.docker.plugins.v1+json")
        .body(Body::from(serde_json::to_string(&err_resp).unwrap()))
        .unwrap();
    Ok(response)
}

fn empty_success_response() -> Result<Response<Body>, Infallible> {
    let response = Response::builder()
        .header("Content-Type", "application/vnd.docker.plugins.v1+json")
        .body(Body::from("{}"))
        .unwrap();
    Ok(response)
}

async fn capture_packets(network_id: String, tun_name: String, db: sled::Db) {
    info!("Starting packet capture on {} for network {}", tun_name, network_id);
    let tun = match TunBuilder::new()
        .name(&tun_name)
        .up()
        .build()
    {
        Ok(mut tuns) => {
            if tuns.is_empty() {
                error!("TUN builder returned empty list for {}", tun_name);
                return;
            }
            tuns.remove(0)
        }
        Err(e) => {
            error!("Failed to open existing TUN device {}: {}", tun_name, e);
            return;
        }
    };

    let packets_tree_name = format!("packets_{}", network_id);
    let packets_tree = match db.open_tree(&packets_tree_name) {
        Ok(tree) => tree,
        Err(e) => {
            error!("Failed to open packet tree for {}: {}", network_id, e);
            return;
        }
    };

    let mut buf = [0u8; 4096];
    loop {
        match tun.recv(&mut buf).await {
            Ok(n) => {
                let packet_data = &buf[..n];
                info!("Captured {} bytes from network {}", n, network_id);

                let timestamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos();

                if let Err(e) = packets_tree.insert(timestamp.to_be_bytes(), packet_data) {
                    error!("Failed to save packet to db: {}", e);
                }
            }
            Err(e) => {
                error!("Error reading from TUN device: {}", e);
                break;
            }
        }
    }
}

pub async fn handle_request(
    req: Request<Body>,
    state: Arc<AppState>,
) -> Result<Response<Body>, Infallible> {
    info!("Request: {} {}", req.method(), req.uri().path());
    match (req.method(), req.uri().path()) {
        (&hyper::Method::POST, "/Plugin.Activate") => {
            let response = ActivateResponse {
                implements: vec!["NetworkDriver".to_string()],
            };
            let json = serde_json::to_string(&response).unwrap();
            let response = Response::builder()
                .header("Content-Type", "application/vnd.docker.plugins.v1+json")
                .body(Body::from(json))
                .unwrap();
            Ok(response)
        }
        (&hyper::Method::POST, "/NetworkDriver.CreateNetwork") => {
            let body_bytes = match hyper::body::to_bytes(req.into_body()).await {
                Ok(bytes) => bytes,
                Err(e) => return error_response(&format!("Failed to read request body: {}", e)),
            };
            let create_req: CreateNetworkRequest = match serde_json::from_slice(&body_bytes) {
                Ok(req) => req,
                Err(e) => return error_response(&format!("Failed to parse request JSON: {}", e)),
            };

            info!("CreateNetwork called for network {}", create_req.network_id);

            let tun_name = format!("nm-{}", &create_req.network_id[..8]);

            match TunBuilder::new()
                .name(&tun_name)
                .up()
                .build()
            {
                Ok(mut tuns) => {
                    if tuns.is_empty() {
                        let msg = format!("TUN device builder returned empty list for {}", tun_name);
                        error!("{}", &msg);
                        return error_response(&msg);
                    }
                    let tun = tuns.remove(0);
                    info!("Created TUN device: {}", tun.name());
                    let networks_tree = state.db.open_tree("networks").unwrap();
                    networks_tree
                        .insert(create_req.network_id.as_bytes(), tun.name().as_bytes())
                        .unwrap();
                    empty_success_response()
                }
                Err(e) => {
                    error!("Failed to create TUN device: {}", e);
                    error_response(&format!("Failed to create TUN device: {}", e))
                }
            }
        }
        (&hyper::Method::POST, "/NetworkDriver.DeleteNetwork") => {
            let body_bytes = match hyper::body::to_bytes(req.into_body()).await {
                Ok(bytes) => bytes,
                Err(e) => return error_response(&format!("Failed to read request body: {}", e)),
            };
            let delete_req: DeleteNetworkRequest = match serde_json::from_slice(&body_bytes) {
                Ok(req) => req,
                Err(e) => return error_response(&format!("Failed to parse request JSON: {}", e)),
            };

            info!("DeleteNetwork called for network {}", delete_req.network_id);

            let networks_tree = state.db.open_tree("networks").unwrap();
            if let Err(e) = networks_tree.remove(delete_req.network_id.as_bytes()) {
                 error!("Failed to remove network from db: {}", e);
                 return error_response(&format!("Failed to remove network from db: {}", e));
            }

            empty_success_response()
        }
        (&hyper::Method::POST, "/NetworkDriver.CreateEndpoint") => {
            info!("Stubbed CreateEndpoint called");
            empty_success_response()
        }
        (&hyper::Method::POST, "/NetworkDriver.DeleteEndpoint") => {
            info!("Stubbed DeleteEndpoint called");
            empty_success_response()
        }
        (&hyper::Method::POST, "/NetworkDriver.Join") => {
            let body_bytes = match hyper::body::to_bytes(req.into_body()).await {
                Ok(bytes) => bytes,
                Err(e) => return error_response(&format!("Failed to read request body: {}", e)),
            };
            let join_req: JoinRequest = match serde_json::from_slice(&body_bytes) {
                Ok(req) => req,
                Err(e) => return error_response(&format!("Failed to parse request JSON: {}", e)),
            };

            info!("Join called for network {} and endpoint {}", join_req.network_id, join_req.endpoint_id);

            let networks_tree = state.db.open_tree("networks").unwrap();
            let tun_name_ivec = match networks_tree.get(&join_req.network_id).unwrap() {
                Some(name) => name,
                None => return error_response("Network not found"),
            };
            let tun_name = String::from_utf8(tun_name_ivec.to_vec()).unwrap();

            tokio::spawn(capture_packets(
                join_req.network_id.clone(),
                tun_name.clone(),
                state.db.clone(),
            ));

            let response_json = serde_json::json!({
                "InterfaceName": {
                    "SrcName": tun_name,
                    "DstPrefix": "eth",
                }
            });
            let response = Response::builder()
                .header("Content-Type", "application/vnd.docker.plugins.v1+json")
                .body(Body::from(serde_json::to_string(&response_json).unwrap()))
                .unwrap();
            Ok(response)
        }
        (&hyper::Method::POST, "/NetworkDriver.Leave") => {
            info!("Stubbed Leave called");
            empty_success_response()
        }
        _ => {
            let mut not_found = Response::new(Body::from("Not Found"));
            *not_found.status_mut() = StatusCode::NOT_FOUND;
            Ok(not_found)
        }
    }
}
