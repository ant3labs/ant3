use ant3::skills::FileBundle;

pub const VERSION: &str = "1.0.0";

pub fn bundle() -> ant3::Result<FileBundle> {
    FileBundle::embedded(&[
        ("manifest.json", include_str!("../assets/manifest.json")),
        (
            "guides/evidence.md",
            include_str!("../assets/guides/evidence.md"),
        ),
        (
            "guides/transfers.md",
            include_str!("../assets/guides/transfers.md"),
        ),
        (
            "skills/browser_operation.md",
            include_str!("../assets/skills/browser_operation.md"),
        ),
        (
            "skills/deep_research.md",
            include_str!("../assets/skills/deep_research.md"),
        ),
    ])
}
