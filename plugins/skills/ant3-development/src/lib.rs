use ant3::skills::FileBundle;

pub const VERSION: &str = "1.0.0";

pub fn bundle() -> ant3::Result<FileBundle> {
    FileBundle::embedded(&[
        ("manifest.json", include_str!("../assets/manifest.json")),
        (
            "guides/acceptance.md",
            include_str!("../assets/guides/acceptance.md"),
        ),
        (
            "guides/inventory.md",
            include_str!("../assets/guides/inventory.md"),
        ),
        (
            "guides/processes.md",
            include_str!("../assets/guides/processes.md"),
        ),
        (
            "guides/repair.md",
            include_str!("../assets/guides/repair.md"),
        ),
        (
            "guides/shipment.md",
            include_str!("../assets/guides/shipment.md"),
        ),
        (
            "skills/file_management.md",
            include_str!("../assets/skills/file_management.md"),
        ),
        (
            "skills/programming.md",
            include_str!("../assets/skills/programming.md"),
        ),
        (
            "skills/verification.md",
            include_str!("../assets/skills/verification.md"),
        ),
    ])
}
