//! Session-scoped MCP access to explicitly exported read-only capabilities.
use crate::{CancellationToken, Registry};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::post,
};
use serde_json::{Value, json};
use std::{io, net::Ipv4Addr};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

const MAX_FRAME: usize = 32 * 1024;

#[derive(Clone)]
struct Session {
    name: String,
    tools: Registry,
    stop: CancellationToken,
}

pub struct Bridge {
    url: String,
    stop: CancellationToken,
}

impl Bridge {
    pub async fn start(name: &str, tools: Registry) -> io::Result<Self> {
        if tools.iter().any(|tool| tool.spec().mutates) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "MCP session exports require read-only capabilities",
            ));
        }
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let address = listener.local_addr()?;
        let path = format!("/{}", uuid::Uuid::new_v4().simple());
        let stop = CancellationToken::new();
        let router = Router::new()
            .route(&path, post(rpc))
            .layer(DefaultBodyLimit::max(MAX_FRAME))
            .with_state(Session {
                name: name.into(),
                tools,
                stop: stop.clone(),
            });
        let shutdown = stop.clone();
        tokio::spawn(async move {
            let _ = axum::serve(listener, router)
                .with_graceful_shutdown(shutdown.cancelled_owned())
                .await;
        });
        Ok(Self {
            url: format!("http://{address}{path}"),
            stop,
        })
    }

    pub fn url(&self) -> &str {
        &self.url
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

async fn rpc(State(session): State<Session>, Json(request): Json<Value>) -> Response {
    if session.stop.is_cancelled() {
        return StatusCode::GONE.into_response();
    }
    let Some(id) = request.get("id") else {
        return StatusCode::ACCEPTED.into_response();
    };
    let result = match request["method"].as_str() {
        Some("initialize") => json!({
            "protocolVersion": request["params"]["protocolVersion"]
                .as_str()
                .filter(|version| matches!(*version, "2024-11-05" | "2025-03-26" | "2025-06-18" | "2025-11-25"))
                .unwrap_or("2025-03-26"),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": session.name, "version": env!("CARGO_PKG_VERSION")}
        }),
        Some("ping") => json!({}),
        Some("tools/list") => {
            let specs = session
                .tools
                .iter()
                .map(|tool| {
                    let spec = tool.spec();
                    json!({
                        "name": spec.name,
                        "description": spec.description,
                        "inputSchema": spec.parameters,
                        "annotations": {"readOnlyHint": true}
                    })
                })
                .collect::<Vec<_>>();
            json!({"tools": specs})
        }
        Some("tools/call") => {
            let name = request["params"]["name"].as_str().unwrap_or_default();
            let arguments = request["params"]
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            match session
                .tools
                .invoke(name, arguments, session.stop.child_token())
                .await
            {
                Ok(output) => {
                    json!({"content": [{"type": "text", "text": output.content.to_string()}]})
                }
                Err(error) => {
                    json!({"isError": true, "content": [{"type": "text", "text": error}]})
                }
            }
        }
        _ => {
            return Json(json!({
                "jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "Method not found"}
            }))
            .into_response();
        }
    };
    Json(json!({"jsonrpc": "2.0", "id": id, "result": result})).into_response()
}

pub async fn stdio_bridge(
    url: &str,
) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let url = reqwest::Url::parse(url)?;
    if url.scheme() != "http"
        || url.host_str() != Some("127.0.0.1")
        || url.port().is_none()
        || url.path().len() != 33
        || !url.path()[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
    {
        return Err("invalid local MCP endpoint".into());
    }
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(15))
        .build()?;
    let mut input = BufReader::new(tokio::io::stdin());
    let mut line = Vec::new();
    let mut output = tokio::io::stdout();
    loop {
        let bytes = (&mut input)
            .take((MAX_FRAME + 1) as u64)
            .read_until(b'\n', &mut line)
            .await?;
        if bytes == 0 {
            break;
        }
        if bytes > MAX_FRAME {
            return Err("MCP frame exceeds the request limit".into());
        }
        let request: Value = serde_json::from_slice(&line)?;
        line.clear();
        let response = client
            .post(url.clone())
            .header("Accept", "application/json, text/event-stream")
            .json(&request)
            .send()
            .await?
            .error_for_status()?;
        if request.get("id").is_some() {
            let response: Value = response.json().await?;
            output.write_all(response.to_string().as_bytes()).await?;
            output.write_all(b"\n").await?;
            output.flush().await?;
        }
    }
    Ok(())
}
