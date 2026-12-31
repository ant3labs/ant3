fn main() {
    for candidate in ["build.rs", "../../plugins/tools/ant3-computer-use/build.rs"] {
        if std::path::Path::new(candidate).exists() {
            println!("cargo:rerun-if-changed={candidate}");
            break;
        }
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        // The CUA capture bridge dynamically links Apple's Swift concurrency runtime.
        println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    }
}
