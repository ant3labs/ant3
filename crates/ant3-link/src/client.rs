use crate::ssh::Tunnel;
use crate::{Identity, Invitation, PREFIX, PairRequest, PairResponse, Routes, valid_secret};
use anyhow::{Context, Result, bail, ensure};
use reqwest::{Client, StatusCode, redirect::Policy};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

#[derive(Clone)]
pub struct Connector {
    routes: Routes,
    host_id: Option<String>,
    http: Client,
    current: Arc<Mutex<ConnectionState>>,
}

#[derive(Default)]
struct ConnectionState {
    active: Option<ActiveRoute>,
    tunnel: Option<Tunnel>,
}

struct ActiveRoute {
    address: String,
    endpoint: String,
    checked: Instant,
}

impl Connector {
    pub fn new(routes: Routes, host_id: Option<String>) -> Result<Self> {
        let http = Client::builder()
            .connect_timeout(Duration::from_secs(2))
            .redirect(Policy::none())
            .no_proxy()
            .build()?;
        Ok(Self {
            routes,
            host_id,
            http,
            current: Default::default(),
        })
    }

    pub async fn endpoint(&self) -> Result<String> {
        if self.host_id.is_none() {
            return Ok(self.routes.list()[0].endpoint.clone());
        }
        let mut current = self.current.lock().await;
        if let Some(active) = current.active.as_ref() {
            if active.checked.elapsed() < Duration::from_secs(4) {
                return Ok(active.endpoint.clone());
            }
        }
        let route = self.probe(&mut current).await?;
        let endpoint = route.endpoint.clone();
        current.active = Some(route);
        Ok(endpoint)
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
        let expected = self.host_id.as_deref().context("missing host identity")?;
        for route in self.routes.list() {
            let endpoint = if route.endpoint.starts_with("ssh://") {
                if !state.tunnel.as_mut().is_some_and(|existing| {
                    existing.address == route.endpoint && existing.running()
                }) {
                    state.tunnel = Tunnel::start(&route.endpoint).await.ok();
                }
                let Some(tunnel) = &state.tunnel else {
                    continue;
                };
                tunnel.endpoint.clone()
            } else {
                route.endpoint.clone()
            };
            let checked = async {
                let identity = self
                    .http
                    .get(format!("{endpoint}{PREFIX}/identity"))
                    .timeout(Duration::from_millis(900))
                    .send()
                    .await?
                    .error_for_status()?
                    .json::<Identity>()
                    .await?;
                Ok::<_, reqwest::Error>(identity.host_id == expected)
            }
            .await;
            if matches!(checked, Ok(true)) {
                if endpoint == route.endpoint {
                    state.tunnel = None;
                }
                return Ok(ActiveRoute {
                    address: route.endpoint.clone(),
                    endpoint,
                    checked: Instant::now(),
                });
            }
        }
        state.active = None;
        state.tunnel = None;
        bail!("无法通过已保存的路径连接此 Ant³ 环境");
    }

    pub async fn pair(invitation: &Invitation, name: String) -> Result<(PairResponse, String)> {
        let connector = Self::new(invitation.routes.clone(), invitation.host_id.clone())?;
        let endpoint = connector.endpoint().await?;
        let response = connector
            .http
            .post(format!("{endpoint}{PREFIX}/pair"))
            .timeout(Duration::from_secs(8))
            .json(&PairRequest {
                code: invitation.code.clone(),
                name,
                host_id: invitation.host_id.clone(),
            })
            .send()
            .await
            .context("无法连接共享环境")?;
        match response.status() {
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
