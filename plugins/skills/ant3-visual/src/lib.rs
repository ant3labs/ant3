use ant3::skills::FileBundle;

pub const VERSION: &str = "1.0.0";

pub fn bundle() -> ant3::Result<FileBundle> {
    FileBundle::embedded(&[
        ("manifest.json", include_str!("../assets/manifest.json")),
        (
            "guides/frames.md",
            include_str!("../assets/guides/frames.md"),
        ),
        (
            "guides/inspection.md",
            include_str!("../assets/guides/inspection.md"),
        ),
        (
            "guides/layout.md",
            include_str!("../assets/guides/layout.md"),
        ),
        (
            "guides/motion.md",
            include_str!("../assets/guides/motion.md"),
        ),
        (
            "guides/windows.md",
            include_str!("../assets/guides/windows.md"),
        ),
        (
            "skills/animation.md",
            include_str!("../assets/skills/animation.md"),
        ),
        (
            "skills/desktop_operation.md",
            include_str!("../assets/skills/desktop_operation.md"),
        ),
        (
            "skills/visual_design.md",
            include_str!("../assets/skills/visual_design.md"),
        ),
    ])
}
