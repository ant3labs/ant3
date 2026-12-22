use ant3::skills::FileBundle;

pub const VERSION: &str = "1.0.0";

pub fn bundle() -> ant3::Result<FileBundle> {
    FileBundle::embedded(&[
        ("manifest.json", include_str!("../assets/manifest.json")),
        (
            "guides/metrics.md",
            include_str!("../assets/guides/metrics.md"),
        ),
        ("guides/pdf.md", include_str!("../assets/guides/pdf.md")),
        (
            "guides/sheets.md",
            include_str!("../assets/guides/sheets.md"),
        ),
        (
            "guides/slides.md",
            include_str!("../assets/guides/slides.md"),
        ),
        ("guides/word.md", include_str!("../assets/guides/word.md")),
        (
            "skills/data_analysis.md",
            include_str!("../assets/skills/data_analysis.md"),
        ),
        (
            "skills/documents.md",
            include_str!("../assets/skills/documents.md"),
        ),
    ])
}
