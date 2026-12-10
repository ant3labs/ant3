use ant3_worker::{AcpExecutors, AcpSource};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension as _};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

pub const PROVIDERS: &str = "acp_providers";

#[derive(Clone, Default, Deserialize, PartialEq, Serialize)]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub inherit_env: Vec<String>,
    pub auth_method: Option<String>,
    pub enabled: bool,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub accent: Option<u32>,
    #[serde(default)]
    pub codex_home: String,
    #[serde(default)]
    pub disabled_models: Vec<String>,
}

impl Provider {
    pub fn validate_identity(&self) -> Result<()> {
        ensure!(
            !self.id.is_empty()
                && self.id.len() <= 64
                && self
                    .id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte)),
            "提供方 ID 可使用字母、数字、下划线和连字符"
        );
        ensure!(!self.name.is_empty(), "请输入提供方名称");
        Ok(())
    }

    pub fn source(&self) -> &str {
        if self.source.is_empty() {
            &self.id
        } else {
            &self.source
        }
    }

    pub fn validate(&self) -> Result<()> {
        self.validate_identity()?;
        ensure!(
            !self.codex_home.contains('\0'),
            "CODEX_HOME 路径包含无效字符"
        );
        ensure!(
            self.codex_home.is_empty()
                || !self.command.starts_with('-') && !self.command.contains('='),
            "请使用有效的 ACP 可执行文件路径"
        );
        ensure!(
            !self.command.is_empty() && !self.command.contains('\0'),
            "请输入可执行命令"
        );
        ensure!(
            self.args.iter().all(|arg| !arg.contains('\0')),
            "启动参数包含无效字符"
        );
        ensure!(
            self.inherit_env.iter().all(|name| {
                !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            }),
            "环境变量名只能使用字母、数字和下划线"
        );
        Ok(())
    }
}

#[derive(Serialize)]
struct Executor<'a> {
    id: &'a str,
    name: &'a str,
    source: &'a str,
    accent: Option<u32>,
    enabled: bool,
    command: String,
    args: Vec<String>,
    inherit_env: &'a [String],
    auth_method: &'a Option<String>,
    #[serde(skip_serializing_if = "<[String]>::is_empty")]
    disabled_models: &'a [String],
}

pub fn expand_home(path: &str) -> PathBuf {
    if let Some(relative) = path.strip_prefix("~/").or_else(|| path.strip_prefix("～/"))
        && let Some(home) = std::env::home_dir()
    {
        return home.join(relative);
    }
    PathBuf::from(path)
}

pub fn launch(provider: &Provider) -> (String, Vec<String>) {
    let command = expand_home(&provider.command)
        .to_string_lossy()
        .into_owned();
    let package_runner = matches!(provider.command.as_str(), "npx" | "uvx");
    if !package_runner && provider.codex_home.is_empty() {
        return (command, provider.args.clone());
    }

    let mut args = Vec::new();
    if package_runner {
        // Finder can omit the package runner and Node.js directories.
        let inherited = std::env::var_os("PATH").unwrap_or_default();
        let mut path = vec![
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
        ];
        if let Some(home) = std::env::home_dir() {
            path.push(home.join(".local/bin"));
        }
        path.extend(std::env::split_paths(&inherited));
        let path = std::env::join_paths(path).unwrap_or(inherited);
        args.push(format!("PATH={}", path.to_string_lossy()));
    }
    if !provider.codex_home.is_empty() {
        args.push(format!(
            "CODEX_HOME={}",
            expand_home(&provider.codex_home).display()
        ));
    }
    args.push(command);
    args.extend(provider.args.clone());
    ("/usr/bin/env".into(), args)
}

pub fn executor_config(providers: &[Provider]) -> Result<Vec<u8>> {
    let entries = providers
        .iter()
        .map(|provider| {
            let (command, args) = if provider.enabled {
                provider.validate()?;
                launch(provider)
            } else {
                (String::new(), Vec::new())
            };
            Ok(Executor {
                id: &provider.id,
                name: &provider.name,
                source: provider.source(),
                accent: provider.accent,
                enabled: provider.enabled,
                command,
                args,
                inherit_env: if provider.enabled {
                    &provider.inherit_env
                } else {
                    &[]
                },
                auth_method: if provider.enabled {
                    &provider.auth_method
                } else {
                    &None
                },
                disabled_models: if provider.enabled {
                    &provider.disabled_models
                } else {
                    &[]
                },
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(serde_json::to_vec_pretty(&entries)?)
}

pub(crate) fn source(database: &Path) -> crate::ServerResult<AcpSource> {
    let db = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(Duration::from_millis(150))?;
    let cache = Mutex::new(CachedExecutors {
        db,
        version: None,
        saved: None,
        executors: AcpExecutors::default(),
    });
    Ok(AcpSource::new(move || {
        let mut cache = cache.lock().expect("ACP configuration cache poisoned");
        if let Err(error) = cache.refresh() {
            eprintln!("Unable to read desktop ACP provider settings: {error}");
        }
        cache.executors.clone()
    }))
}

struct CachedExecutors {
    db: Connection,
    version: Option<i64>,
    saved: Option<String>,
    executors: AcpExecutors,
}

impl CachedExecutors {
    fn refresh(&mut self) -> rusqlite::Result<()> {
        let version = self
            .db
            .query_row("PRAGMA data_version", [], |row| row.get(0))?;
        if self.version == Some(version) {
            return Ok(());
        }
        let exists = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='desktop_preferences')",
            [],
            |row| row.get::<_, bool>(0),
        )?;
        let saved = if exists {
            self.db
                .query_row(
                    "SELECT value FROM desktop_preferences WHERE key = ?",
                    [PROVIDERS],
                    |row| row.get::<_, String>(0),
                )
                .optional()?
        } else {
            None
        };
        self.version = Some(version);
        if self.saved != saved {
            self.saved = saved;
            match self.saved.as_deref().map(parse).transpose() {
                Ok(executors) => self.executors = executors.unwrap_or_default(),
                Err(_) => eprintln!(
                    "Unable to load external agents from desktop preferences: invalid ACP provider configuration"
                ),
            }
        }
        Ok(())
    }
}

fn parse(saved: &str) -> Result<AcpExecutors> {
    let providers: Vec<Provider> = serde_json::from_str(saved)?;
    let config = executor_config(&providers)?;
    AcpExecutors::parse(&config).map_err(anyhow::Error::msg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Options, start};
    use serde_json::{Value, json};

    #[tokio::test]
    async fn running_daemon_applies_desktop_agent_changes() {
        let root = std::env::temp_dir().join(format!("ant3-acp-{}", uuid::Uuid::new_v4()));
        let (stop, stopped) = tokio::sync::oneshot::channel();
        let daemon = start(
            Options {
                port: 0,
                data_dir: root.clone(),
                codex_config_dir: None,
                model: String::new(),
                allow_process_plugins: false,
                acp_executors: None,
                imported_history_db: None,
            },
            async {
                let _ = stopped.await;
            },
        )
        .await
        .unwrap();
        let token = std::fs::read_to_string(root.join("token")).unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let read_ids = |endpoint| {
            let request = client
                .get(format!(
                    "http://127.0.0.1:{}/api/v1/{endpoint}",
                    daemon.port
                ))
                .bearer_auth(token.trim());
            async move {
                let catalog: Value = request
                    .send()
                    .await
                    .unwrap()
                    .error_for_status()
                    .unwrap()
                    .json()
                    .await
                    .unwrap();
                catalog["agent_executors"].clone()
            }
        };
        assert_eq!(read_ids("settings/catalog").await, json!([]));
        let db = ant3_storage::database::open(&root).unwrap();
        db.execute_batch(
            "CREATE TABLE desktop_preferences(key TEXT PRIMARY KEY, value TEXT NOT NULL)",
        )
        .unwrap();
        let mut provider = Provider {
            id: "fixture".into(),
            name: "Fixture".into(),
            enabled: true,
            command: "fixture".into(),
            ..Provider::default()
        };
        let save = |provider: &Provider| {
            db.execute(
                "INSERT OR REPLACE INTO desktop_preferences VALUES (?, ?)",
                [PROVIDERS, &serde_json::to_string(&[provider]).unwrap()],
            )
            .unwrap();
        };
        save(&provider);
        assert_eq!(read_ids("settings/catalog").await, json!(["fixture"]));
        assert_eq!(read_ids("snapshot").await, json!(["fixture"]));
        provider.enabled = false;
        save(&provider);
        assert_eq!(read_ids("settings/catalog").await, json!([]));
        provider.enabled = true;
        save(&provider);
        assert_eq!(read_ids("snapshot").await, json!(["fixture"]));
        db.execute("DELETE FROM desktop_preferences WHERE key = ?", [PROVIDERS])
            .unwrap();
        assert_eq!(read_ids("settings/catalog").await, json!([]));
        drop(db);
        stop.send(()).unwrap();
        daemon.wait().await.unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }
}
