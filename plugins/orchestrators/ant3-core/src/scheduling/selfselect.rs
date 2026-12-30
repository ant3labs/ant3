//! Response sampling for each idle peer and each signal revision.
use crate::algorithms::division::responds;
use std::hash::{DefaultHasher, Hash, Hasher};

pub struct Draw(u64);

impl Draw {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_add(0x9E37_79B9_7F4A_7C15))
    }
    pub fn accepts(&mut self, stimulus: f64, threshold: f64) -> bool {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        responds(stimulus.max(0.2), threshold, z as f64 / u64::MAX as f64)
    }
}

pub fn accepts_check(
    root: &str,
    trail: &str,
    deposits: Option<i64>,
    agent: &str,
    stimulus: f64,
    threshold: f64,
) -> bool {
    let mut hash = DefaultHasher::new();
    (root, trail, deposits, agent).hash(&mut hash);
    responds(stimulus, threshold, hash.finish() as f64 / u64::MAX as f64)
}

pub struct Claim<'a> {
    pub task_id: &'a str,
    pub root: &'a str,
    pub agent: &'a str,
    pub preset: &'a str,
    pub version: &'a str,
    pub stimulus: f64,
    pub threshold: f64,
}
impl Claim<'_> {
    pub fn input(&self) -> String {
        format!(
            "Execute self-selected task {}. Use the board to inspect its scope and any completed contributions. When delivering the final root summary, if key metrics, comparisons, roadmap phases, or action checklists make the overview much clearer than plain paragraphs, you may embed a concise ```openui``` block (rooted at `root = Col([...])` using Card, Row, Grid, Badge, Table, Chart, Title, Text, List) alongside brief Markdown takeaways and artifact links.",
            self.task_id
        )
    }
    pub fn reason(&self) -> String {
        format!(
            "self-selected: stimulus {:.3} vs threshold {:.3}",
            self.stimulus, self.threshold
        )
    }
}
