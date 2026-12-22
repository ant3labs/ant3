use ant3::skills::FileBundle;

pub const VERSION: &str = "1.0.0";

pub fn bundle() -> ant3::Result<FileBundle> {
    FileBundle::embedded(&[
        ("manifest.json", include_str!("../assets/manifest.json")),
        (
            "skills/skill_creator.md",
            include_str!("../assets/skills/skill_creator.md"),
        ),
        (
            "skills/task_scheduling.md",
            include_str!("../assets/skills/task_scheduling.md"),
        ),
    ])
}
