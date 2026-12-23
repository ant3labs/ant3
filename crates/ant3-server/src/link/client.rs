use super::discovery::Proof;
use super::{Identity, Invitation, PREFIX, PairRequest, PairResponse, Routes, valid_secret};
use super::{Route, RouteCatalog};
use ant3_plugin_api::transport::{TransportConnection, TransportProvider};
use anyhow::{Context, Result, bail, ensure};
use futures_util::{StreamExt, stream};
use reqwest::{Client, StatusCode, redirect::Policy};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

const ROUTE_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone)]
pub struct Connector {
    routes: Routes,
    host_id: Option<String>,
    http: Client,
    current: Arc<Mutex<ConnectionState>>,
    discovery: Option<Discovery>,
    transports: Vec<Arc<dyn TransportProvider>>,
}

#[derive(Default)]
struct ConnectionState {
    active: Option<ActiveRoute>,
    tunnel: Option<(String, Box<dyn TransportConnection>)>,
    discovery_checked: Option<Instant>,
    catalog: Option<RouteCatalog>,
}

#[derive(Clone)]
struct Discovery {
    token: String,
    cache: Arc<dyn RouteCatalogStore>,
}

/// Host-provided persistence for a paired environment's authenticated routes.
pub trait RouteCatalogStore: Send + Sync {
    fn load(&self) -> Result<Option<RouteCatalog>>;
    fn save(&self, catalog: &RouteCatalog) -> Result<()>;
}

struct ActiveRoute {
    address: String,
    endpoint: String,
    checked: Option<Instant>,
}

impl Connector {
    pub fn new(
        routes: Routes,
        host_id: Option<String>,
        transports: Vec<Arc<dyn TransportProvider>>,
    ) -> Result<Self> {
        let http = Client::builder()
            .connect_timeout(ROUTE_TIMEOUT)
            .redirect(Policy::none())
            .no_proxy()
            .build()?;
        Ok(Self {
            routes,
            host_id,
            http,
            current: Default::default(),
            discovery: None,
            transports,
        })
    }

    /// Enable discovery for a paired client. The cache contains routes and a public key.
    pub fn with_discovery(mut self, token: String, cache: Arc<dyn RouteCatalogStore>) -> Self {
        self.discovery = Some(Discovery { token, cache });
        self
    }

    pub async fn endpoint(&self) -> Result<String> {
        let mut current = self.current.lock().await;
        if let Some(active) = current.active.as_ref()
            && active
                .checked
                .is_some_and(|checked| checked.elapsed() < Duration::from_secs(30))
        {
            return Ok(active.endpoint.clone());
        }
        if current.catalog.is_none()
            && current.discovery_checked.is_none()
            && let Some(discovery) = &self.discovery
        {
            current.catalog = read_catalog(discovery, self.host_id.as_deref()).await;
        }
        let route = self.probe(&mut current).await?;
        let endpoint = route.endpoint.clone();
        if let Some(discovery) = &self.discovery
            && current
                .discovery_checked
                .is_none_or(|checked| checked.elapsed() >= Duration::from_secs(60))
        {
            current.discovery_checked = Some(Instant::now());
            self.refresh_catalog(discovery, &route, &mut current).await;
        }
        current.active = Some(route);
        Ok(endpoint)
    }

    pub fn discovered_routes(&self) -> Vec<String> {
        self.current
            .try_lock()
            .ok()
            .and_then(|state| state.catalog.as_ref().map(|catalog| catalog.routes.clone()))
            .unwrap_or_default()
    }

    async fn refresh_catalog(
        &self,
        discovery: &Discovery,
        route: &ActiveRoute,
        state: &mut ConnectionState,
    ) {
        let result = async {
            let response = self
                .http
                .get(format!("{}{PREFIX}/routes", route.endpoint))
                .bearer_auth(&discovery.token)
                .timeout(ROUTE_TIMEOUT)
                .send()
                .await?
                .error_for_status()?;
            response.json::<RouteCatalog>().await
        }
        .await;
        let Ok(mut catalog) = result else { return };
        if !catalog.validate(self.host_id.as_deref())
            || state.catalog.as_ref().is_some_and(|old| {
                old.public_key != catalog.public_key || old.host_id != catalog.host_id
            })
        {
            return;
        }
        catalog.routes.retain(|origin| Route::new(origin).is_ok());
        if state.catalog.as_ref() == Some(&catalog) {
            return;
        }
        write_catalog(discovery, &catalog).await;
        state.catalog = Some(catalog);
    }

    pub fn current_endpoint(&self) -> Option<String> {
        self.current
            .try_lock()
            .ok()?
            .active
            .as_ref()
            .map(|route| route.address.clone())
    }

    pub async fn active_endpoint(&self) -> Option<String> {
        self.current
            .lock()
            .await
            .active
            .as_ref()
            .map(|route| route.address.clone())
    }

    pub async fn recheck(&self) {
        let mut current = self.current.lock().await;
        if let Some(active) = &mut current.active {
            active.checked = None;
        }
        current.discovery_checked = None;
    }

    pub async fn invalidate(&self, endpoint: &str) {
        let mut current = self.current.lock().await;
        if current
            .active
            .as_ref()
            .is_some_and(|route| route.endpoint == endpoint)
        {
            current.active = None;
        }
    }

    async fn probe(&self, state: &mut ConnectionState) -> Result<ActiveRoute> {
        let catalog = state.catalog.clone();
        let additional = catalog
            .iter()
            .flat_map(|catalog| catalog.routes.iter())
            .filter(|address| {
                !self
                    .routes
                    .list()
                    .iter()
                    .any(|route| &route.endpoint == *address)
            });
        let mut candidates: Vec<_> = self
            .routes
            .list()
            .iter()
            .map(|route| (&route.endpoint, false))
            .chain(additional.map(|address| (address, true)))
            .collect();
        if let Some(active) = &state.active
            && let Some(index) = candidates
                .iter()
                .position(|(address, _)| **address == active.address)
        {
            candidates[..=index].rotate_right(1);
        }
        // Only race direct checks. A transport may allocate resources, so wait
        // until earlier direct routes have failed before opening it.
        for batch in candidates.chunk_by(|a, b| direct_route(a.0) && direct_route(b.0)) {
            let (address, learned) = batch[0];
            let (address, endpoint) = if !direct_route(address) {
                if !state
                    .tunnel
                    .as_mut()
                    .is_some_and(|(route, connection)| route == address && connection.running())
                {
                    let Some((scheme, _)) = address.split_once("://") else {
                        continue;
                    };
                    let Some(provider) = self.transports.iter().find(|p| p.scheme() == scheme)
                    else {
                        continue;
                    };
                    state.tunnel = provider
                        .connect(address)
                        .await
                        .ok()
                        .map(|connection| (address.clone(), connection));
                }
                let Some((_, connection)) = &state.tunnel else {
                    continue;
                };
                let Ok(endpoint) = super::normalize_endpoint(connection.endpoint()) else {
                    continue;
                };
                if !self.verified(&endpoint, learned, catalog.as_ref()).await {
                    continue;
                }
                (address, endpoint)
            } else {
                let catalog = catalog.as_ref();
                let checks = stream::iter(0..batch.len())
                    .map(|index| async move {
                        let (url, learned) = batch[index];
                        if index != 0 {
                            tokio::time::sleep(Duration::from_millis(400)).await;
                        }
                        self.verified(url, learned, catalog).await.then_some(url)
                    })
                    .buffer_unordered(3);
                let Some(url) = checks.filter_map(std::future::ready).next().await else {
                    continue;
                };
                (url, url.clone())
            };
            return Ok(ActiveRoute {
                address: address.clone(),
                endpoint,
                checked: Some(Instant::now()),
            });
        }
        state.active = None;
        state.tunnel = None;
        bail!("无法通过已保存的路径连接此 Ant³ 环境");
    }

    async fn verified(
        &self,
        endpoint: &str,
        learned: bool,
        catalog: Option<&RouteCatalog>,
    ) -> bool {
        if learned {
            return match catalog {
                Some(catalog) => self.prove_route(endpoint, catalog, ROUTE_TIMEOUT).await,
                None => false,
            };
        }
        match self
            .host_id
            .as_deref()
            .or_else(|| catalog.map(|c| c.host_id.as_str()))
        {
            Some(expected) => self.match_identity(endpoint, expected, ROUTE_TIMEOUT).await,
            None => true,
        }
    }

    async fn match_identity(&self, endpoint: &str, expected: &str, timeout: Duration) -> bool {
        let checked = async {
            let identity = self
                .http
                .get(format!("{endpoint}{PREFIX}/identity"))
                .timeout(timeout)
                .send()
                .await?
                .error_for_status()?
                .json::<Identity>()
                .await?;
            Ok::<_, reqwest::Error>(identity.host_id == expected)
        }
        .await;
        matches!(checked, Ok(true))
    }

    async fn prove_route(&self, endpoint: &str, catalog: &RouteCatalog, timeout: Duration) -> bool {
        let nonce = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let checked = async {
            let proof = self
                .http
                .get(format!("{endpoint}{PREFIX}/route-proof?nonce={nonce}"))
                .timeout(timeout)
                .send()
                .await?
                .error_for_status()?
                .json::<Proof>()
                .await?;
            catalog.verify(&nonce, proof)
        }
        .await;
        checked.is_ok()
    }

    /// Check or revoke a saved Worker session without claiming a Run.
    pub async fn worker_session(&self, token: &str, revoke: bool) -> Result<bool> {
        let endpoint = self.endpoint().await?;
        let method = if revoke {
            reqwest::Method::DELETE
        } else {
            reqwest::Method::GET
        };
        let response = self
            .http
            .request(method, format!("{endpoint}{PREFIX}/session"))
            .header(super::DEVICE_TYPE_HEADER, super::device_kind())
            .bearer_auth(token)
            .timeout(Duration::from_secs(8))
            .send()
            .await?;
        match response.status() {
            StatusCode::UNAUTHORIZED => Ok(false),
            StatusCode::NO_CONTENT if revoke => Ok(true),
            StatusCode::OK if !revoke => {
                Ok(response.json::<u8>().await? == super::WORKER_PERMISSION)
            }
            status => bail!("Worker session request failed (HTTP {status})"),
        }
    }

    pub async fn worker_request(
        &self,
        token: &str,
        operation: &impl serde::Serialize,
    ) -> Result<reqwest::Response> {
        let endpoint = self.endpoint().await?;
        let mut request = self
            .http
            .post(format!("{endpoint}{PREFIX}{}", super::WORKER_PATH))
            .header(super::DEVICE_TYPE_HEADER, super::device_kind())
            .timeout(Duration::from_secs(8))
            .bearer_auth(token)
            .json(operation);
        if let Some(host) = &self.host_id {
            request = request.header("x-ant3-host", host);
        }
        match request.send().await {
            Ok(response) => Ok(response),
            Err(error) => {
                self.invalidate(&endpoint).await;
                Err(error.into())
            }
        }
    }

    pub async fn pair(
        invitation: &Invitation,
        name: String,
        transports: Vec<Arc<dyn TransportProvider>>,
    ) -> Result<(PairResponse, String)> {
        Self::redeem(invitation, name, false, transports).await
    }

    pub async fn pair_worker(
        invitation: &Invitation,
        name: String,
        transports: Vec<Arc<dyn TransportProvider>>,
    ) -> Result<PairResponse> {
        let (pair, _) = Self::redeem(invitation, name, true, transports).await?;
        ensure!(
            pair.permissions == super::WORKER_PERMISSION,
            "Use an invitation created with ant3 share invite --worker"
        );
        Ok(pair)
    }

    async fn redeem(
        invitation: &Invitation,
        name: String,
        worker_only: bool,
        transports: Vec<Arc<dyn TransportProvider>>,
    ) -> Result<(PairResponse, String)> {
        let connector = Self::new(
            invitation.routes.clone(),
            invitation.host_id.clone(),
            transports,
        )?;
        let endpoint = connector.endpoint().await?;
        let response = connector
            .http
            .post(format!("{endpoint}{PREFIX}/pair"))
            .timeout(ROUTE_TIMEOUT)
            .json(&PairRequest {
                code: invitation.code.clone(),
                name,
                device_type: Some(super::device_kind().into()),
                host_id: invitation.host_id.clone(),
                worker_only,
            })
            .send()
            .await
            .context("无法连接共享环境")?;
        match response.status() {
            StatusCode::UNAUTHORIZED if worker_only => {
                bail!("Provide an unused Worker invitation from ant3 share invite --worker")
            }
            StatusCode::UNAUTHORIZED => bail!("配对链接已过期、已撤销或已使用"),
            StatusCode::OK => {}
            status => bail!("配对失败（HTTP {status}）"),
        }
        let response: PairResponse = response
            .json()
            .await
            .context("共享服务返回了无效的配对数据")?;
        ensure!(valid_secret(&response.token), "共享服务返回了无效的会话");
        Ok((
            response,
            connector.active_endpoint().await.unwrap_or(endpoint),
        ))
    }
}

fn direct_route(address: &str) -> bool {
    address.starts_with("http://") || address.starts_with("https://")
}

async fn read_catalog(discovery: &Discovery, expected: Option<&str>) -> Option<RouteCatalog> {
    let cache = discovery.cache.clone();
    let catalog = tokio::task::spawn_blocking(move || cache.load())
        .await
        .ok()?
        .ok()??;
    catalog.validate(expected).then_some(catalog)
}

async fn write_catalog(discovery: &Discovery, catalog: &RouteCatalog) {
    let cache = discovery.cache.clone();
    let catalog = catalog.clone();
    let saved = tokio::task::spawn_blocking(move || cache.save(&catalog)).await;
    if let Ok(Err(error)) = saved {
        eprintln!("could not save Ant³ route catalog: {error:#}");
    }
}
