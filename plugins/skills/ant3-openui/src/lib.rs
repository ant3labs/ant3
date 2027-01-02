use ant3::skills::FileBundle;

pub const VERSION: &str = "1.0.0";

pub fn bundle() -> ant3::Result<FileBundle> {
    FileBundle::embedded(&[
        ("manifest.json", include_str!("../assets/manifest.json")),
        (
            "guides/components.md",
            include_str!("../assets/guides/components.md"),
        ),
        (
            "skills/openui.md",
            include_str!("../assets/skills/openui.md"),
        ),
    ])
}
