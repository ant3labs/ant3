//! Command-line execution device connected to a colony's sharing gateway.
use crate::link::{Connector, Invitation, Routes};
use crate::{
    ServerResult,
    api::worker::{Operation, WORKER_PROTOCOL_VERSION},
};
use ant3_models::Models;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{path::Path, time::Duration};

#[derive(Serialize, Deserialize)]
struct Connection {
    token: String,
    host: String,
    routes: Vec<String>,
}

pub async fn join(data_dir: &Path, invitation: &str, name: String) -> ServerResult<()> {
    let invitation: Invitation = invitation.parse()?;
    let host = invitation
        .host_id
        .clone()
        .ok_or("Worker invitations require a colony identity")?;
    let pair =
        Connector::pair_worker(&invitation, name, crate::link::transport::providers()?).await?;
    let connection = Connection {
        token: pair.token,
        host,
        routes: invitation
            .routes
            .list()
            .iter()
            .map(|route| route.endpoint.clone())
            .collect(),
    };
    let db = ant3_storage::Database::open(&ant3_storage::database::path(data_dir))?;
    db.save_remote_worker_connection(&serde_json::to_string(&connection)?)?;
    Ok(())
}

pub async fn run(data_dir: &Path) -> ServerResult<()> {
    run_with_ready(data_dir, || Ok(())).await
}

pub async fn run_with_ready(
    data_dir: &Path,
    ready: impl FnOnce() -> ServerResult<()>,
) -> ServerResult<()> {
    let Some(connection) = load_connection(data_dir)? else {
        return Err("Join a colony first with ant3 worker join".into());
    };
    let connector = connection.connector()?;
    let model = Models::from_env()
        .default_provider()
        .ok_or("Configure a model provider on this execution device before running the Worker")?;
    ready()?;
    let stop = tokio::signal::ctrl_c();
    tokio::pin!(stop);
    loop {
        tokio::select! {
            result = &mut stop => return Ok(result?),
            result = rpc(&connector, &connection.token, &Operation::Claim { protocol_version: WORKER_PROTOCOL_VERSION }) => {
                match result {
                    Ok(Value::Null) => {}
                    Ok(assignment) => {
                        let assignment = serde_json::from_value(assignment)?;
                        if let Err(error) = ant3_platform::worker_runtime::execute_remote(&Transport::gateway(&connector, &connection.token), model.clone(), assignment).await {
                            eprintln!("Remote Run: {error}");
                        }
                        continue;
                    }
                    Err(error) if error.is::<AuthorizationLost>() => return Err(error),
                    Err(error) => eprintln!("Colony Worker: {error}"),
                }
            }
        }
        tokio::select! {
            result = &mut stop => return Ok(result?),
            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
    }
}

impl Connection {
    fn connector(&self) -> ServerResult<Connector> {
        Ok(Connector::new(
            Routes::new(&self.routes)?,
            Some(self.host.clone()),
            crate::link::transport::providers()?,
        )?)
    }
}

fn load_connection(data_dir: &Path) -> ServerResult<Option<Connection>> {
    let path = ant3_storage::database::path(data_dir);
    if !path.try_exists()? {
        return Ok(None);
    }
    let db = ant3_storage::Database::open(&path)?;
    db.load_remote_worker_connection()?
        .map(|body| serde_json::from_str(&body))
        .transpose()
        .map_err(Into::into)
}

pub async fn status(data_dir: &Path) -> ServerResult<Value> {
    use serde_json::json;
    let Some(connection) = load_connection(data_dir)? else {
        return Ok(json!({"paired":false,"data_dir":data_dir}));
    };
    let accepted = connection
        .connector()?
        .worker_session(&connection.token, false)
        .await;
    Ok(json!({
        "paired":true,
        "host_id":connection.host,
        "data_dir":data_dir,
        "routes":connection.routes,
        "session":match accepted {
            Ok(true) => "accepted",
            Ok(false) => "revoked_or_expired",
            Err(_) => "unreachable",
        },
        "model_configured":Models::from_env().default_provider().is_some(),
    }))
}

pub async fn leave(data_dir: &Path) -> ServerResult<()> {
    let Some(connection) = load_connection(data_dir)? else {
        return Ok(());
    };
    connection
        .connector()?
        .worker_session(&connection.token, true)
        .await?;
    let db = ant3_storage::Database::open(&ant3_storage::database::path(data_dir))?;
    db.clear_remote_worker_connection(&connection.token)?;
    Ok(())
}

pub(crate) struct Transport<'a> {
    connector: &'a Connector,
    token: &'a str,
}

impl<'a> Transport<'a> {
    pub(crate) fn gateway(connector: &'a Connector, token: &'a str) -> Self {
        Self { connector, token }
    }
}

#[async_trait::async_trait]
impl ant3_platform::worker_runtime::RemoteTransport for Transport<'_> {
    async fn call(
        &self,
        operation: &Operation,
    ) -> ant3_platform::worker_runtime::RemoteResult<Value> {
        rpc(self.connector, self.token, operation).await
    }

    fn workshop_store(&self) -> Option<&ant3_platform::worker_runtime::Host> {
        None
    }
}

pub(crate) struct OwnedWorkshopTransport {
    peer: std::sync::Arc<crate::api::workshop::Peer>,
    store: Option<ant3_platform::worker_runtime::Host>,
}

impl OwnedWorkshopTransport {
    pub(crate) fn new(
        peer: std::sync::Arc<crate::api::workshop::Peer>,
        store: Option<ant3_platform::worker_runtime::Host>,
    ) -> Self {
        Self { peer, store }
    }
}

#[async_trait::async_trait]
impl ant3_platform::worker_runtime::RemoteTransport for OwnedWorkshopTransport {
    async fn call(
        &self,
        operation: &Operation,
    ) -> ant3_platform::worker_runtime::RemoteResult<Value> {
        Ok(self.peer.worker(operation).await?)
    }

    fn workshop_store(&self) -> Option<&ant3_platform::worker_runtime::Host> {
        self.store.as_ref()
    }
}

#[derive(Debug)]
struct AuthorizationLost;

impl std::fmt::Display for AuthorizationLost {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("Worker authorization is no longer valid. Pair again with ant3 worker join.")
    }
}

impl std::error::Error for AuthorizationLost {}

async fn rpc(connector: &Connector, token: &str, operation: &Operation) -> ServerResult<Value> {
    let response = connector.worker_request(token, operation).await?;
    let status = response.status();
    if matches!(status.as_u16(), 401 | 403) && matches!(operation, Operation::Claim { .. }) {
        return Err(AuthorizationLost.into());
    }
    if status.is_success() {
        return Ok(response.json().await?);
    }
    let body: Value = response.json().await.unwrap_or(Value::Null);
    let code = body["error"]["code"]
        .as_str()
        .unwrap_or("worker_request_failed");
    Err(format!("{code} (HTTP {status})").into())
}
