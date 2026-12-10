use std::{path::Path, process::Command};

pub(crate) async fn run(bin_dir: Option<&Path>) -> ant3_cli::client::ClientResult<()> {
    if !cfg!(target_os = "linux") {
        return Err("ant3 install is supported on Linux".into());
    }

    let dependencies = Command::new("/bin/sh")
        .args(["-eu", "-c", include_str!("install-dependencies.sh")])
        .status()?;
    if !dependencies.success() {
        return Err("could not prepare the built-in Harness dependencies".into());
    }
    ant3_server::check_harness(None).await?;

    let executable = std::env::current_exe()?;
    let home = std::env::home_dir().ok_or("cannot determine the current user's home directory")?;
    let default_dir = home.join(".local/bin");
    let bin_dir = bin_dir.unwrap_or(&default_dir);
    let status = Command::new("/bin/sh")
        .args(["-eu", "-c", INSTALL_BINARY, "ant3 install"])
        .arg(&executable)
        .arg(bin_dir)
        .status()?;
    if !status.success() {
        return Err("could not install the Ant³ binary".into());
    }
    println!(
        "Built-in Harness verified. Ant³ installed at {}",
        bin_dir.join("ant3").display()
    );
    println!("Start Ant³ with `ant3 up`, then open the Model Providers page printed at startup.");
    Ok(())
}

const INSTALL_BINARY: &str = r#"
mkdir -p -- "$2"
destination=$2/ant3
if ! [ "$1" -ef "$destination" ]; then
    staged=$(mktemp -- "$2/.ant3.XXXXXXXX")
    trap 'rm -f -- "$staged"' EXIT
    install -m 0755 -- "$1" "$staged"
    mv -fT -- "$staged" "$destination"
fi
"#;
