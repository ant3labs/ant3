//! macOS idle-sleep assertion driven purely by kernel-owned runtime settings and run state.

#[cfg(target_os = "macos")]
mod macos {
    use ant3_platform::store::Store;
    use objc2_foundation::NSString;
    use std::time::{Duration, Instant};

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

    pub async fn watch_managed_runs(store: Store) {
        let mut assertion = None;
        let mut last_checked = None;
        let mut last_error = None;
        let mut interval = tokio::time::interval(Duration::from_secs(2));
        loop {
            interval.tick().await;
            let keep_awake = store
                .settings_config()
                .map(|settings| settings.keep_awake)
                .unwrap_or(true);
            if !keep_awake {
                assertion = None;
                last_checked = None;
                last_error = None;
                continue;
            }
            let result = store
                .has_running_run()
                .map_err(|error| anyhow::anyhow!(error.1))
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
        }
    }
}

#[cfg(target_os = "macos")]
pub use macos::watch_managed_runs;
