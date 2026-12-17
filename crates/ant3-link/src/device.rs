//! Only a coarse hardware class leaves the machine. Never infer it from the user's label.
use std::sync::LazyLock;

pub fn device_kind() -> &'static str {
    static KIND: LazyLock<&str> = LazyLock::new(|| detect().unwrap_or(std::env::consts::OS));
    *KIND
}

#[cfg(any(target_os = "macos", test))]
fn mac_family(model: &str) -> Option<&'static str> {
    let model = model.trim().to_ascii_lowercase();
    [
        ("macbook", "macbook"),
        ("mac mini", "mac_mini"),
        ("macmini", "mac_mini"),
        ("mac studio", "mac_studio"),
        ("macstudio", "mac_studio"),
        ("imac", "imac"),
        ("mac pro", "mac_pro"),
        ("macpro", "mac_pro"),
        ("xserve", "server"),
    ]
    .into_iter()
    .find_map(|(prefix, kind)| model.starts_with(prefix).then_some(kind))
}

#[cfg(target_os = "macos")]
fn detect() -> Option<&'static str> {
    // Recent Apple silicon identifiers (MacXX,Y) do not encode a product family.
    use std::process::Command;
    if let Ok(info) = Command::new("/usr/sbin/ioreg")
        .args(["-p", "IODeviceTree", "-n", "product", "-r", "-d", "1"])
        .output()
    {
        for line in String::from_utf8_lossy(&info.stdout).lines() {
            if let Some(value) = line.trim().strip_prefix("\"product-name\" = <\"")
                && let Some(kind) = mac_family(value)
            {
                return Some(kind);
            }
        }
    }
    let model = Command::new("/usr/sbin/sysctl")
        .args(["-n", "hw.model"])
        .output()
        .ok()?;
    mac_family(&String::from_utf8_lossy(&model.stdout))
}

#[cfg(any(target_os = "linux", test))]
fn chassis(code: u8) -> Option<&'static str> {
    // SMBIOS System Enclosure (type 3).
    match code {
        8..=10 | 14 | 31 | 32 => Some("laptop"),
        17 | 23 | 28 | 29 => Some("server"),
        13 => Some("all_in_one"),
        3..=7 | 15 | 16 | 35 | 36 => Some("desktop"),
        30 => Some("tablet"),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
fn detect() -> Option<&'static str> {
    use std::fs::read_to_string;
    let read = |key: &str| read_to_string(format!("/sys/class/dmi/id/{key}")).unwrap_or_default();
    let vendor = read("sys_vendor");
    if matches!(
        vendor.trim(),
        "Amazon EC2"
            | "DigitalOcean"
            | "Hetzner"
            | "Alibaba Cloud"
            | "OracleCloud"
            | "Tencent Cloud"
    ) || matches!(
        read("product_name").trim(),
        "Google Compute Engine" | "Alibaba Cloud ECS"
    ) || matches!(
        read_to_string("/run/cloud-init/cloud-id")
            .unwrap_or_default()
            .trim(),
        "aws" | "azure" | "gce" | "oracle" | "digitalocean" | "openstack" | "aliyun"
    ) || read_to_string("/etc/os-release")
        .unwrap_or_default()
        .lines()
        .any(|line| matches!(line, "VARIANT_ID=server" | "VARIANT_ID=\"server\""))
    {
        return Some("server");
    }
    chassis(read("chassis_type").trim().parse().ok()?)
}

#[cfg(target_os = "windows")]
fn detect() -> Option<&'static str> {
    let output = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "(Get-CimInstance Win32_ComputerSystem).PCSystemType",
        ])
        .output()
        .ok()?;
    match String::from_utf8_lossy(&output.stdout).trim() {
        "2" => Some("laptop"),
        "1" | "3" => Some("desktop"),
        "4" | "5" | "6" | "7" => Some("server"),
        _ => None,
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn detect() -> Option<&'static str> {
    None
}

#[test]
fn hardware_families() {
    assert_eq!(
        mac_family("MacBook Air (13-inch, M4, 2025)"),
        Some("macbook")
    );
    assert_eq!(mac_family("Mac Studio"), Some("mac_studio"));
    assert_eq!(mac_family("Macmini8,1"), Some("mac_mini"));
    assert_eq!(mac_family("Mac mini (M4)"), Some("mac_mini"));
    assert_eq!(mac_family("Mac16,12"), None);
    assert_eq!(chassis(23), Some("server"));
    assert_eq!(chassis(10), Some("laptop"));
    assert_eq!(chassis(2), None);
}
