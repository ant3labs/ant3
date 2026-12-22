//! OpenSSH transport for forward tunnels and outbound relays.
use ant3_link::SshRoute;
use ant3_plugin_api::{
    Capability, Plugin, PluginKind, PluginManifest,
    transport::{TransportConnection, TransportProvider, TransportRelay},
};
use anyhow::{Context, Result, bail};
use std::sync::Arc;
use std::{
    net::{Ipv4Addr, TcpListener},
    process::Stdio,
    time::Duration,
};
use tokio::{
    net::TcpStream,
    process::{Child, Command},
    time::{Instant, sleep},
};

struct Tunnel {
    endpoint: String,
    child: Child,
}

impl Tunnel {
    async fn start(address: &str) -> Result<Self> {
        let route = SshRoute::parse(address)?;
        let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let local = socket.local_addr()?;
        drop(socket);
        let mut child = ssh_command(
            &route,
            "-L",
            &format!("{local}:127.0.0.1:{}", route.share_port),
        )
        .spawn()
        .context("无法启动 OpenSSH")?;
        let deadline = Instant::now() + Duration::from_secs(4);
        while Instant::now() < deadline {
            if child.try_wait()?.is_some() {
                bail!("SSH 连接失败，请检查主机、已信任的主机密钥和登录密钥");
            }
            if TcpStream::connect(local).await.is_ok() {
                return Ok(Self {
                    endpoint: format!("http://{local}"),
                    child,
                });
            }
            sleep(Duration::from_millis(80)).await;
        }
        bail!("SSH 转发连接超时");
    }
}

impl TransportConnection for Tunnel {
    fn endpoint(&self) -> &str {
        &self.endpoint
    }

    fn running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

fn ssh_command(route: &SshRoute, flag: &str, mapping: &str) -> Command {
    let mut command = Command::new("/usr/bin/ssh");
    command
        .args(["-F", "none", "-N", "-T", "-o", "BatchMode=yes"])
        .args([
            "-o",
            "StrictHostKeyChecking=yes",
            "-o",
            "ExitOnForwardFailure=yes",
        ])
        .args([
            "-o",
            "ConnectTimeout=3",
            "-o",
            "ServerAliveInterval=10",
            "-o",
            "ServerAliveCountMax=2",
        ])
        .args(["-o", "ForwardAgent=no", "-o", "ForwardX11=no"])
        .args(["-p", &route.port.to_string()])
        .args([flag, mapping]);
    if let Some(user) = &route.user {
        command.args(["-l", user]);
    }
    command
        .args(["--", &route.host])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    command
}

/// Keeps a loopback-only listener on the relay open over an outbound SSH session.
struct OutboundRelay(tokio::task::JoinHandle<()>);

impl OutboundRelay {
    fn start(address: &str, local_port: u16, runtime: &tokio::runtime::Handle) -> Result<Self> {
        let route = SshRoute::parse(address)?;
        anyhow::ensure!(local_port != 0, "invalid local sharing port");
        let mapping = format!("127.0.0.1:{}:127.0.0.1:{local_port}", route.share_port);
        let _enter = runtime.enter();
        let child = ssh_command(&route, "-R", &mapping)
            .spawn()
            .context("cannot launch outbound SSH relay")?;
        let task = runtime.spawn(async move {
            let mut child = child;
            let mut interval = Duration::from_secs(2);
            loop {
                let started = Instant::now();
                let _ = child.wait().await;
                if started.elapsed() > Duration::from_secs(30) {
                    interval = Duration::from_secs(2);
                }
                loop {
                    sleep(interval).await;
                    interval = (interval * 2).min(Duration::from_secs(30));
                    match ssh_command(&route, "-R", &mapping).spawn() {
                        Ok(restarted) => {
                            child = restarted;
                            break;
                        }
                        Err(error) => {
                            eprintln!("Ant³ outbound SSH relay could not restart: {error}")
                        }
                    }
                }
            }
        });
        Ok(Self(task))
    }
}

impl Drop for OutboundRelay {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl TransportRelay for OutboundRelay {}

struct SshTransport;

#[async_trait::async_trait]
impl TransportProvider for SshTransport {
    fn scheme(&self) -> &str {
        "ssh"
    }

    async fn connect(
        &self,
        address: &str,
    ) -> ant3_plugin_api::Result<Box<dyn TransportConnection>> {
        let tunnel = Tunnel::start(address)
            .await
            .map_err(|error| error.to_string())?;
        Ok(Box::new(tunnel))
    }

    fn relay(
        &self,
        address: &str,
        local_port: u16,
        runtime: &tokio::runtime::Handle,
    ) -> ant3_plugin_api::Result<Box<dyn TransportRelay>> {
        let relay = OutboundRelay::start(address, local_port, runtime)
            .map_err(|error| error.to_string())?;
        Ok(Box::new(relay))
    }
}

struct SshPlugin {
    manifest: PluginManifest,
}

impl Plugin for SshPlugin {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }
    fn capabilities(&self) -> Vec<Capability> {
        Vec::new()
    }
    fn transport_provider(&self) -> Option<Arc<dyn TransportProvider>> {
        Some(Arc::new(SshTransport))
    }
}

pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(SshPlugin {
        manifest: PluginManifest::new("ant3-ssh", env!("CARGO_PKG_VERSION"), PluginKind::Connector),
    })
}
