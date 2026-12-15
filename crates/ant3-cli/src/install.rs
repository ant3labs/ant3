use crate::output::Mode;
use ant3_cli::client::ClientResult;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

const BIN: &str = if cfg!(windows) { "ant3.exe" } else { "ant3" };
const MAX: u64 = 512 * 1024 * 1024;
fn destination(dir: Option<&Path>) -> ClientResult<PathBuf> {
    let dir = match dir {
        Some(dir) => dir.to_path_buf(),
        None => std::env::home_dir()
            .ok_or("cannot find home directory")?
            .join(".local/bin"),
    };
    Ok(dir.join(BIN))
}

#[cfg(windows)]
fn user_path(dir: &Path, add: bool) -> ClientResult<()> {
    let status = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            r#"
$ErrorActionPreference='Stop'
$d=$env:ANT3_INSTALL_DIR
$p=@([Environment]::GetEnvironmentVariable('Path','User') -split ';' | Where-Object { $_ })
if ($env:ANT3_ADD -eq '1') {
  if ($p -notcontains $d) {
    [Environment]::SetEnvironmentVariable('Path',(($p + $d) -join ';'),'User')
    [Environment]::SetEnvironmentVariable('ANT3_ADDED_PATH',$d,'User')
  }
} elseif ([Environment]::GetEnvironmentVariable('ANT3_ADDED_PATH','User') -eq $d) {
  [Environment]::SetEnvironmentVariable('Path',(($p | Where-Object { $_ -ne $d }) -join ';'),'User')
  [Environment]::SetEnvironmentVariable('ANT3_ADDED_PATH',$null,'User')
}
"#,
        ])
        .env("ANT3_INSTALL_DIR", dir)
        .env("ANT3_ADD", if add { "1" } else { "0" })
        .status()?;
    if !status.success() {
        return Err("Could not update user PATH".into());
    }
    Ok(())
}

fn replace(path: &Path, mut source: impl Read, expected: Option<&str>) -> ClientResult<()> {
    let dir = path.parent().ok_or("missing install directory")?;
    fs::create_dir_all(dir)?;
    let staged = dir.join(format!(".ant3-{}-{}", std::process::id(), BIN));
    let mut create = fs::OpenOptions::new();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut create, 0o700);
    let mut out = create.write(true).create_new(true).open(&staged)?;
    let result = (move || -> ClientResult<()> {
        let bytes = std::io::copy(&mut source.by_ref().take(MAX + 1), &mut out)?;
        if bytes > MAX || bytes == 0 {
            return Err("invalid binary size".into());
        }
        out.flush()?;
        out.sync_all()?;
        // The immediately invoked closure can otherwise retain the writable
        // handle through and_then. Linux refuses exec with ETXTBSY in that case.
        drop(out);
        Ok(())
    })()
    .and_then(|()| {
        if let Some(version) = expected {
            let check = Command::new(&staged).arg("--version").output()?;
            if !check.status.success()
                || !String::from_utf8_lossy(&check.stdout)
                    .starts_with(&format!("ant3 {version} {} ", env!("ANT3_TARGET")))
            {
                return Err("unexpected version in update".into());
            }
            if !Command::new(&staged)
                .args(["doctor", "--harness"])
                .output()?
                .status
                .success()
            {
                return Err("updated Harness failed self-check".into());
            }
        }
        #[cfg(windows)]
        if path.exists() {
            let backup = path.with_file_name(format!(".ant3-{}.old", std::process::id()));
            fs::rename(path, &backup)?;
            if let Err(err) = fs::rename(&staged, path) {
                fs::rename(&backup, path)?;
                return Err(err.into());
            }
            defer_delete(&backup)?;
            return Ok(());
        }
        fs::rename(&staged, path)?;
        Ok(())
    });
    if result.is_err() {
        let _ = fs::remove_file(&staged);
    }
    result
}

#[cfg(windows)]
fn defer_delete(path: &Path) -> ClientResult<()> {
    if fs::remove_file(path).is_ok() {
        return Ok(());
    }
    Command::new("powershell.exe").args(["-NoProfile","-NonInteractive","-Command",
        "Wait-Process -Id $env:ANT3_PID -ErrorAction SilentlyContinue; Remove-Item -LiteralPath $env:ANT3_OLD -Force"])
        .env("ANT3_PID",std::process::id().to_string()).env("ANT3_OLD",path)
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn()?;
    Ok(())
}

pub(crate) async fn run(bin_dir: Option<&Path>, mode: Mode) -> ClientResult<()> {
    ant3_server::check_harness(None).await?;
    let path = destination(bin_dir)?;
    let source = std::env::current_exe()?;
    if path.canonicalize().ok().as_ref() != Some(&source) {
        replace(&path, fs::File::open(source)?, None)?;
    }
    #[cfg(windows)]
    if bin_dir.is_none() {
        user_path(path.parent().unwrap(), true)?;
    }
    mode.write(
        &json!({"installed":path,"harness":"ok","next_step":"ant3 up"}),
        || {
            format!(
                "Harness verified. Start Ant³ Server with \"{}\" up\n",
                path.display()
            )
        },
    )
}

pub(crate) fn uninstall(bin_dir: Option<&Path>, mode: Mode) -> ClientResult<()> {
    let path = destination(bin_dir)?;
    if path.is_symlink() || path.canonicalize()? != std::env::current_exe()?.canonicalize()? {
        return Err(
            "Run uninstall from the installed ant3 binary. Supply its --bin-dir if customized."
                .into(),
        );
    }
    #[cfg(unix)]
    fs::remove_file(&path)?;
    #[cfg(windows)]
    {
        if bin_dir.is_none() {
            user_path(path.parent().unwrap(), false)?;
        }
        let old = path.with_file_name(format!(".ant3-{}.old", std::process::id()));
        fs::rename(&path, &old)?;
        defer_delete(&old)?;
    }
    mode.detail(
        "Removed executable. Data retained.",
        json!({"removed":path,"data_retained":true}),
    )
}

fn asset(version: &str) -> String {
    let (os, ext) = match std::env::consts::OS {
        "windows" => ("windows", "zip"),
        "macos" => ("macos", "tar.gz"),
        _ => ("linux", "tar.gz"),
    };
    format!("ant3-v{version}-{os}-{}.{ext}", std::env::consts::ARCH)
}

fn checksum(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn apply_update(path: &Path, version: &str, data: &[u8], checksums: &str) -> ClientResult<()> {
    let expected = format!("{}  {}", checksum(data), asset(version));
    if !checksums.lines().any(|line| line == expected) {
        return Err("SHA256 mismatch".into());
    }
    if cfg!(windows) {
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(data))?;
        let file = zip.by_name(BIN)?;
        if file.is_file() && !file.is_symlink() {
            return replace(path, file, Some(version));
        }
    } else {
        let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(data));
        for file in tar.entries()? {
            let file = file?;
            if file.header().entry_type().is_file() && file.path()?.as_ref() == Path::new(BIN) {
                return replace(path, file, Some(version));
            }
        }
    }
    Err("release archive has no ant3 binary".into())
}

pub(crate) async fn update(mode: Mode, offline: Option<(PathBuf, String)>) -> ClientResult<()> {
    if let Some((path, digest)) = offline {
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or("invalid archive name")?;
        let version = name
            .strip_prefix("ant3-v")
            .and_then(|s| s.split_once('-'))
            .ok_or("expected an Ant³ release archive")?
            .0;
        if name != asset(version)
            || semver::Version::parse(version)? < semver::Version::parse(env!("CARGO_PKG_VERSION"))?
        {
            return Err("wrong target or older release".into());
        }
        if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("invalid SHA256".into());
        }
        let mut data = Vec::new();
        fs::File::open(&path)?
            .take(MAX + 1)
            .read_to_end(&mut data)?;
        if data.len() > MAX as usize {
            return Err("release too large".into());
        }
        apply_update(
            &std::env::current_exe()?,
            version,
            &data,
            &format!("{}  {name}", digest.to_ascii_lowercase()),
        )?;
        return mode.detail(
            "Updated executable. Stop and start the server to load it.",
            json!({"updated":version}),
        );
    }
    let http = reqwest::Client::builder()
        .https_only(true)
        .timeout(Duration::from_secs(300))
        .user_agent("ant3-updater")
        .build()?;
    let info: serde_json::Value = http
        .get("https://api.github.com/repos/ant3labs/ant3/releases/latest")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let version = info["tag_name"]
        .as_str()
        .and_then(|v| v.strip_prefix('v'))
        .ok_or("invalid release tag")?;
    let latest = semver::Version::parse(version)?;
    if latest <= semver::Version::parse(env!("CARGO_PKG_VERSION"))? || !latest.pre.is_empty() {
        return mode.detail(
            "No newer stable release",
            json!({"version":env!("CARGO_PKG_VERSION")}),
        );
    }
    let base = format!("https://github.com/ant3labs/ant3/releases/download/v{version}");
    let sums = http
        .get(format!("{base}/SHA256SUMS"))
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    let mut response = http
        .get(format!("{base}/{}", asset(version)))
        .send()
        .await?
        .error_for_status()?;
    let mut data = vec![];
    while let Some(chunk) = response.chunk().await? {
        if data.len() + chunk.len() > MAX as usize {
            return Err("release too large".into());
        }
        data.extend_from_slice(&chunk);
    }
    apply_update(&std::env::current_exe()?, version, &data, &sums)?;
    mode.detail(
        "Updated executable. Stop and start the server to load it.",
        json!({"updated":version}),
    )
}

#[test]
fn checksum_must_match_exact_platform() {
    let sums = format!("{}  {}.other", checksum(b"bad"), asset("0.1.2"));
    assert_eq!(
        apply_update(Path::new("unused"), "0.1.2", b"bad", &sums)
            .unwrap_err()
            .to_string(),
        "SHA256 mismatch"
    );
}

#[cfg(unix)]
#[test]
fn staged_executable_can_run_before_replacing_the_old_version() {
    let dir = std::env::temp_dir().join(format!("ant3-upgrade-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join(BIN);
    fs::write(&path, b"previous").unwrap();
    let script = format!(
        "#!/bin/sh\ncase \"$1\" in\n--version) echo 'ant3 0.1.1 {} sample';;\ndoctor) test \"$2\" = --harness;;\n*) exit 1;;\nesac\n",
        env!("ANT3_TARGET")
    );
    assert!(replace(&path, script.as_bytes(), Some("0.1.2")).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"previous");
    replace(&path, script.as_bytes(), Some("0.1.1")).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), script);
    fs::remove_dir_all(dir).unwrap();
}
