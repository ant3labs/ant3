//! Protocol between the macOS App's service manager and its managed kernel.
use crate::{Daemon, Options};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    future::Future,
    io::ErrorKind,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixListener,
    signal::unix::{SignalKind, signal},
    sync::{OwnedRwLockWriteGuard, oneshot},
    time::{sleep, timeout},
};

pub const FLAG: &str = "--app-daemon";
pub const PROTOCOL_FLAG: &str = "--desktop-runtime-protocol";
pub const EXPORT_LEGACY_DESKTOP_STORE_FLAG: &str = "--export-legacy-desktop-store";
pub const PROTOCOL_VERSION: &str = "1";
pub const CONTROL_SOCKET: &str = "daemon-control.sock";
const RPC: Duration = Duration::from_secs(3);

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct LaunchSpec {
    pub desktop_dir: PathBuf,
    pub data_dir: PathBuf,
    pub port: u16,
    pub codex_config_dir: Option<PathBuf>,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub development_executable: Option<PathBuf>,
}

type IdleReservation = OwnedRwLockWriteGuard<()>;

#[cfg(target_os = "macos")]
pub async fn run_managed(spec: LaunchSpec) -> Result<()> {
    let wake = crate::desktop_power::watch_managed_runs(
        spec.data_dir.clone(),
        spec.desktop_dir.clone(),
    );
    run(spec, wake).await
}

pub fn export_legacy_desktop_store(dir: &Path) -> Result<()> {
    use ant3_storage::repositories::desktop::{DesktopReader, LegacyDesktopExport};
    use std::io::Write as _;

    let database = ant3_storage::database::path(dir);
    let payload = if database.is_file() {
        let reader = DesktopReader::open(&database, Duration::from_secs(5))?;
        reader.export_legacy_store()?
    } else {
        LegacyDesktopExport {
            preferences: Default::default(),
            environments: Vec::new(),
            imported_sessions: Vec::new(),
        }
    };
    let mut stdout = std::io::stdout().lock();
    serde_json::to_writer(&mut stdout, &payload)?;
    stdout.write_all(b"\n")?;
    stdout.flush()?;
    Ok(())
}

pub async fn run(
    spec: LaunchSpec,
    background: impl Future<Output = ()> + Send + 'static,
) -> Result<()> {
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let executable = spec
        .development_executable
        .clone()
        .unwrap_or(std::env::current_exe()?);
    let image = executable_identity(&executable)?;
    let preferences = ant3_storage::database::path(&spec.desktop_dir);
    let options = Options {
        data_dir: spec.data_dir.clone(),
        port: spec.port,
        codex_config_dir: spec.codex_config_dir.clone(),
        model: spec.model.clone(),
        acp_executors: None,
        imported_history_db: Some(preferences.clone()),
        kernel: Vec::new(),
    };
    let mut delays = [200, 400, 800, 1600].into_iter();
    let (stop, daemon) = loop {
        let (stop, stopped) = oneshot::channel();
        match crate::start_with_desktop_preferences(
            options.clone(),
            async {
                let _ = stopped.await;
            },
            Some(preferences.clone()),
        )
        .await
        {
            Ok(daemon) => break (stop, daemon),
            Err(error) => {
                let in_use = error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == ErrorKind::AddrInUse)
                    || error.to_string() == "another daemon already owns this data directory";
                if in_use && let Some(delay) = delays.next() {
                    sleep(Duration::from_millis(delay)).await;
                } else {
                    return Err(anyhow::Error::from_boxed(error));
                }
            }
        }
    };
    let socket_path = spec.desktop_dir.join(CONTROL_SOCKET);
    let listener = (|| -> Result<UnixListener> {
        match fs::remove_file(&socket_path) {
            Ok(()) => (),
            Err(error) if error.kind() == ErrorKind::NotFound => (),
            Err(error) => return Err(error.into()),
        }
        Ok(UnixListener::bind(&socket_path)?)
    })();
    let listener = match listener {
        Ok(listener) => listener,
        Err(error) => {
            let _ = stop.send(());
            daemon.wait().await.map_err(anyhow::Error::from_boxed)?;
            return Err(error);
        }
    };
    let status = serde_json::to_vec(&spec)?;
    let wake = tokio::spawn(background);
    let idle = tokio::select! {
        _ = terminate.recv() => Ok(None),
        _ = interrupt.recv() => Ok(None),
        _ = daemon.stopping() => Ok(None),
        idle = control_loop(&listener, &daemon, &status) => idle,
        idle = wait_for_update(&executable, image, &daemon) => Ok(Some(idle)),
    };
    let _ = stop.send(());
    let result = daemon.wait().await.map_err(anyhow::Error::from_boxed);
    let control = idle.map(drop);
    wake.abort();
    let _ = wake.await;
    control?;
    result
}

fn executable_identity(path: &Path) -> std::io::Result<(u64, u64, std::time::SystemTime)> {
    let metadata = path.metadata()?;
    Ok((metadata.dev(), metadata.ino(), metadata.modified()?))
}

async fn wait_for_update(
    executable: &Path,
    image: (u64, u64, std::time::SystemTime),
    daemon: &Daemon,
) -> IdleReservation {
    loop {
        sleep(Duration::from_secs(5)).await;
        if executable_identity(executable).is_ok_and(|current| current != image)
            && let Ok(Some(idle)) = daemon.reserve_idle().await
        {
            return idle;
        }
    }
}

async fn control_loop(
    listener: &UnixListener,
    daemon: &Daemon,
    status: &[u8],
) -> Result<Option<IdleReservation>> {
    loop {
        let (mut stream, _) = listener.accept().await?;
        if !stream
            .peer_cred()
            .is_ok_and(|peer| peer.uid() == unsafe { libc::getuid() })
        {
            continue;
        }
        match timeout(RPC, stream.read_u8()).await {
            Ok(Ok(b'P')) => {
                let _ = timeout(RPC, async {
                    stream.write_u8(b'P').await?;
                    stream.write_u32(status.len() as u32).await?;
                    stream.write_all(status).await
                })
                .await;
            }
            Ok(Ok(b'I')) => match daemon.reserve_idle().await {
                Ok(Some(idle)) => {
                    if stream.write_u8(b'I').await.is_ok()
                        && matches!(
                            timeout(Duration::from_secs(45), stream.read_u8()).await,
                            Ok(Ok(b'R'))
                        )
                        && stream.write_u8(b'R').await.is_ok()
                    {
                        return Ok(Some(idle));
                    }
                }
                Ok(None) => {
                    let _ = stream.write_u8(b'B').await;
                }
                Err(_) => {
                    let _ = stream.write_u8(b'E').await;
                }
            },
            Ok(Ok(b'R')) if stream.write_u8(b'R').await.is_ok() => return Ok(None),
            _ => (),
        }
    }
}
