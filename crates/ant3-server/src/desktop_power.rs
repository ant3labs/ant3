//! macOS idle-sleep assertion and managed run watcher for embedded desktop daemons.

#[cfg(target_os = "macos")]
mod macos {
    use ant3_storage::repositories::{desktop::DesktopReader, desktop_store};
    use objc2_foundation::NSString;
    use std::{
        path::{Path, PathBuf},
        time::{Duration, Instant},
    };

    const PREFERENCE: &str = "background_activity";

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPMAssertionCreateWithName(
            assertion_type: &NSString,
            level: u32,
            name: &NSString,
            id: &mut u32,
        ) -> i32;
        fn IOPMAssertionRelease(id: u32) -> i32;
    }

    struct IdleSleepAssertion(u32);

    impl IdleSleepAssertion {
        fn acquire() -> anyhow::Result<Self> {
            const LEVEL_ON: u32 = 255;
            let mut id = 0;
            // Both strings live through the call and IOKit copies the assertion description.
            let status = unsafe {
                IOPMAssertionCreateWithName(
                    &NSString::from_str("PreventUserIdleSystemSleep"),
                    LEVEL_ON,
                    &NSString::from_str("Ant³ 智能体正在工作"),
                    &mut id,
                )
            };
            anyhow::ensure!(status == 0, "无法保持系统唤醒（IOKit {status:#x}）");
            Ok(Self(id))
        }
    }

    impl Drop for IdleSleepAssertion {
        fn drop(&mut self) {
            // This instance owns the assertion returned by IOKit.
            unsafe { IOPMAssertionRelease(self.0) };
        }
    }

    pub async fn watch_managed_runs(data_dir: PathBuf, desktop_dir: PathBuf) {
        let (wake, enabled) = tokio::sync::watch::channel(true);
        let read_preferences = async {
            let database = ant3_storage::database::path(&desktop_dir);
            let mut connection = None;
            let mut interval = tokio::time::interval(Duration::from_secs(2));
            loop {
                interval.tick().await;
                let value = match desktop_store::read_preference(&desktop_dir, PREFERENCE) {
                    Ok(Some(value)) => Some(value),
                    _ => {
                        if connection.is_none() {
                            connection = DesktopReader::open(&database, Duration::ZERO).ok();
                        }
                        connection
                            .as_ref()
                            .and_then(|db| db.preference(PREFERENCE).ok())
                    }
                };
                if let Some(value) = value {
                    let keep_awake = value
                        .and_then(|value| serde_json::from_str::<serde_json::Value>(&value).ok())
                        .and_then(|value| {
                            value.get("keep_awake").and_then(serde_json::Value::as_bool)
                        })
                        .unwrap_or(true);
                    wake.send_if_modified(|enabled| {
                        let changed = *enabled != keep_awake;
                        *enabled = keep_awake;
                        changed
                    });
                }
            }
        };
        tokio::select! {
            _ = read_preferences => (),
            _ = watch_local_runs(ant3_storage::database::path(&data_dir), enabled) => (),
        }
    }

    async fn watch_local_runs(
        database: PathBuf,
        mut enabled: tokio::sync::watch::Receiver<bool>,
    ) {
        let mut connection = None;
        let mut assertion = None;
        let mut last_checked = None;
        let mut last_error = None;
        loop {
            if !*enabled.borrow_and_update() {
                assertion = None;
                connection = None;
                last_checked = None;
                if enabled.changed().await.is_err() {
                    return;
                }
                continue;
            }

            let result = local_run_active(&database, &mut connection)
                .inspect(|_| last_checked = Some(Instant::now()))
                .and_then(|active| {
                    if !active {
                        assertion = None;
                    } else if assertion.is_none() {
                        assertion = Some(IdleSleepAssertion::acquire()?);
                    }
                    Ok(())
                });
            if let Err(error) = result {
                let message = error.to_string();
                if last_error.as_ref() != Some(&message) {
                    eprintln!("无法监测本机任务的唤醒状态：{message}");
                    last_error = Some(message);
                }
                if last_checked.is_some_and(|time| time.elapsed() >= Duration::from_secs(10)) {
                    assertion = None;
                }
            } else {
                last_error = None;
            }

            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(2)) => (),
                changed = enabled.changed() => {
                    if changed.is_err() { return; }
                }
            }
        }
    }

    fn local_run_active(
        path: &Path,
        connection: &mut Option<DesktopReader>,
    ) -> anyhow::Result<bool> {
        if connection.is_none() {
            *connection = Some(DesktopReader::open(path, Duration::ZERO)?);
        }
        connection
            .as_ref()
            .expect("local run database is open")
            .has_running_run()
    }
}

#[cfg(target_os = "macos")]
pub use macos::watch_managed_runs;
