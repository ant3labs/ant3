use anyhow::{Context, Result, ensure};
use url::Url;

use crate::link::limits::ROUTE_ENDPOINT_BYTES as MAX_ENDPOINT_BYTES;

pub struct SshRoute {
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

#[cfg(feature = "ssh")]
mod tunnel;
#[cfg(feature = "ssh")]
pub(super) use tunnel::plugin;
