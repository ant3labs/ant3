use crate::output::Mode;
use serde_json::json;
use std::{
    path::Path,
    process::{Command, Stdio},
};

pub(crate) async fn run(bin_dir: Option<&Path>, mode: Mode) -> ant3_cli::client::ClientResult<()> {
    if cfg!(target_os = "linux") {
        let dependencies = installer(mode)
            .args(["-eu", "-c", include_str!("install-dependencies.sh")])
            .status()?;
        if !dependencies.success() {
            return Err("could not prepare the built-in Harness dependencies".into());
        }
    } else if !cfg!(target_os = "macos") {
        return Err("ant3 install supports Linux and macOS".into());
    }
    ant3_server::check_harness(None).await?;

    let executable = std::env::current_exe()?;
    let home = std::env::home_dir().ok_or("cannot determine the current user's home directory")?;
    let default_dir = home.join(".local/bin");
    let bin_dir = bin_dir.unwrap_or(&default_dir);
    let status = installer(mode)
        .args(["-eu", "-c", INSTALL_BINARY, "ant3 install"])
        .arg(&executable)
        .arg(bin_dir)
        .status()?;
    if !status.success() {
        return Err("could not install the Ant³ binary".into());
    }
    let path = bin_dir.join("ant3");
    let next_step = if cfg!(target_os = "macos") {
        "Open the Ant³ app to start its local daemon. Run ant3 doctor to check it."
    } else {
        "Start the daemon with ant3 up. Use ant3 models --help to configure a model service."
    };
    mode.write(
        &json!({"installed": path, "harness": "ok", "next_step": next_step}),
        || {
            format!(
                "Built-in Harness verified. Ant³ installed at {}\n{next_step}\n",
                path.display()
            )
        },
    )
}

fn installer(mode: Mode) -> Command {
    let mut command = Command::new("/bin/sh");
    if mode.is_json() {
        command.stdout(Stdio::from(std::io::stderr()));
    }
    command
}

const INSTALL_BINARY: &str = r#"
mkdir -p -- "$2"
destination=$2/ant3
if ! [ "$1" -ef "$destination" ]; then
    if [ -d "$destination" ]; then
        printf '%s is a directory\n' "$destination" >&2
        exit 1
    fi
    staged=$(mktemp "$2/.ant3.XXXXXXXX")
    trap 'rm -f -- "$staged"' EXIT
    install -m 0755 -- "$1" "$staged"
    mv -f -- "$staged" "$destination"
fi
"#;
