use crate::valid_secret;
use anyhow::{Context, Result, ensure};
use std::{
    net::{IpAddr, Ipv4Addr},
    str::FromStr,
};
use url::{Host, Url};
use uuid::Uuid;

use crate::limits::{DISCOVERED_ROUTES as MAX_ROUTES, PAIRING_ROUTES};
use crate::limits::ROUTE_ENDPOINT_BYTES as MAX_ENDPOINT_BYTES;
const PAIR_PATH: &str = "/ant3-share/pair";
const MULTI_ROUTE_LINK: &str = "ant3://link/ant3-share/pair";

/// The connection path is descriptive. TLS and loopback rules are validated separately.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    pub endpoint: String,
}

impl Route {
    pub fn new(endpoint: &str) -> Result<Self> {
        let endpoint = endpoint.trim();
        let endpoint = if endpoint.starts_with("ssh://") {
            SshRoute::parse(endpoint)?.url.into()
        } else {
            normalize_endpoint(endpoint)?
        };
        Ok(Self { endpoint })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Routes(Vec<Route>);

impl Routes {
    pub fn new(endpoints: impl IntoIterator<Item = impl AsRef<str>>) -> Result<Self> {
        let mut routes = Vec::new();
        for endpoint in endpoints {
            let route = Route::new(endpoint.as_ref())?;
            if !routes.contains(&route) {
                ensure!(
                    routes.len() < MAX_ROUTES,
                    "a workbench supports up to {MAX_ROUTES} routes"
                );
                routes.push(route);
            }
        }
        ensure!(!routes.is_empty(), "at least one route is required");
        Ok(Self(routes))
    }

    pub fn list(&self) -> &[Route] {
        &self.0
    }

    pub fn invitation(&self, host_id: &str, code: &str) -> Result<String> {
        ensure!(
            Uuid::parse_str(host_id).is_ok() && valid_secret(code),
            "invalid pairing identity"
        );
        let primary = &self.0[0].endpoint;
        let (mut url, first_alternate) = if primary.starts_with("ssh://") {
            (Url::parse(MULTI_ROUTE_LINK)?, 0)
        } else {
            (Url::parse(primary)?, 1)
        };
        url.set_path(PAIR_PATH);
        {
            let mut query = url.query_pairs_mut();
            query.append_pair("host", host_id);
            // The link only bootstraps pairing. The authenticated response carries the full catalog.
            for route in self.0.iter().take(PAIRING_ROUTES).skip(first_alternate) {
                query.append_pair("via", &route.endpoint);
            }
        }
        url.set_fragment(Some(code));
        Ok(url.into())
    }
}

pub struct Invitation {
    pub routes: Routes,
    pub host_id: Option<String>,
    pub code: String,
}

impl FromStr for Invitation {
    type Err = anyhow::Error;

    fn from_str(link: &str) -> Result<Self> {
        ensure!(link.len() <= crate::limits::PAIRING_LINK_BYTES, "pairing link is too long");
        let mut url = Url::parse(link.trim()).context("invalid Ant³ pairing link")?;
        ensure!(url.path() == PAIR_PATH, "invalid Ant³ pairing path");
        let envelope = url.scheme() == "ant3";
        if envelope {
            ensure!(
                url.host_str() == Some("link")
                    && url.port().is_none()
                    && url.username().is_empty()
                    && url.password().is_none(),
                "invalid pairing URL"
            );
        }
        let code = url
            .fragment()
            .filter(|s| valid_secret(s))
            .context("invalid pairing code")?
            .to_owned();
        let mut host_id = None;
        let mut alternatives = Vec::new();
        for (key, value) in url.query_pairs() {
            match key.as_ref() {
                "host" if host_id.is_none() && Uuid::parse_str(&value).is_ok() => {
                    host_id = Some(value.into_owned())
                }
                "via" if alternatives.len() < PAIRING_ROUTES - usize::from(!envelope) => {
                    alternatives.push(value.into_owned())
                }
                _ => anyhow::bail!("invalid Ant³ pairing parameters"),
            }
        }
        ensure!(
            alternatives.is_empty() || host_id.is_some(),
            "alternate routes require a host identity"
        );
        url.set_fragment(None);
        url.set_query(None);
        url.set_path("/");
        let primary = (!envelope).then_some(url.as_str());
        let routes = Routes::new(
            primary
                .into_iter()
                .chain(alternatives.iter().map(String::as_str)),
        )?;
        Ok(Self {
            routes,
            host_id,
            code,
        })
    }
}

/// HTTPS works on any host. HTTP is limited to loopback and literal private
/// addresses. A private HTTP path is only suitable for a trusted network.
pub fn normalize_endpoint(value: &str) -> Result<String> {
    let value = value.trim();
    ensure!(
        value.len() <= MAX_ENDPOINT_BYTES,
        "route address is too long"
    );
    let url = Url::parse(value).context("invalid route address")?;
    let private = match url.host() {
        Some(Host::Domain(domain)) => domain == "localhost",
        Some(Host::Ipv4(ip)) => private_ip(ip.into()),
        Some(Host::Ipv6(ip)) => private_ip(ip.into()),
        None => false,
    };
    ensure!(
        url.host().is_some()
            && (url.scheme() == "https" || (private && url.scheme() == "http"))
            && url.path() == "/"
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "use an HTTPS origin, or HTTP with a loopback or private IP address"
    );
    Ok(url.origin().ascii_serialization())
}

fn private_ipv4(ip: Ipv4Addr) -> bool {
    let [first, second, ..] = ip.octets();
    ip.is_loopback() || ip.is_private() || (first == 100 && (64..=127).contains(&second))
}

pub(crate) fn private_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => private_ipv4(ip),
        IpAddr::V6(ip) => ip.is_loopback() || ip.is_unique_local(),
    }
}

pub(crate) struct SshRoute {
    pub url: Url,
    pub host: String,
    pub user: Option<String>,
    pub port: u16,
    pub share_port: u16,
}

impl SshRoute {
    pub fn parse(value: &str) -> Result<Self> {
        ensure!(
            value.len() <= MAX_ENDPOINT_BYTES,
            "route address is too long"
        );
        let url = Url::parse(value).context("invalid SSH route")?;
        let host = url
            .host_str()
            .context("SSH route is missing a host")?
            .trim_matches(['[', ']']);
        let user = url.username();
        ensure!(
            url.scheme() == "ssh"
                && !host.is_empty()
                && !host.starts_with('-')
                && host
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".:-_".contains(&b))
                && !user.starts_with('-')
                && user
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                && url.password().is_none()
                && matches!(url.path(), "" | "/")
                && url.fragment().is_none(),
            "use ssh://user@host:port?port=7344"
        );
        let port = url.port().unwrap_or(22);
        let mut arguments = url.query_pairs();
        let share_port = match arguments.next() {
            Some((name, value)) if name == "port" => value
                .parse::<u16>()
                .context("invalid remote sharing port")?,
            None => 7344,
            _ => anyhow::bail!("SSH routes accept only the remote sharing port"),
        };
        ensure!(
            arguments.next().is_none() && port != 0 && share_port != 0,
            "invalid SSH route port"
        );
        let user = (!user.is_empty()).then(|| user.to_owned());
        let host = host.to_owned();
        Ok(Self {
            url,
            host,
            user,
            port,
            share_port,
        })
    }
}
