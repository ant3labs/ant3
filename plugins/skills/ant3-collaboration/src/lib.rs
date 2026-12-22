use ant3::skills::FileBundle;

pub const VERSION: &str = "1.0.0";

pub fn bundle() -> ant3::Result<FileBundle> {
    FileBundle::embedded(&[
        ("manifest.json", include_str!("../assets/manifest.json")),
        (
            "guides/coordination.md",
            include_str!("../assets/guides/coordination.md"),
        ),
        (
            "guides/verdict.md",
            include_str!("../assets/guides/verdict.md"),
        ),
        (
            "skills/collaboration.md",
            include_str!("../assets/skills/collaboration.md"),
        ),
        (
            "skills/review.md",
            include_str!("../assets/skills/review.md"),
        ),
    ])
}
