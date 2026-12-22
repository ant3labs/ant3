/// Adjudication outcome for a conflicting write (expected_revision stale).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Adjudication {
    /// New claim has strictly stronger evidence: it supersedes the current.
    Supersede,
    /// Current claim keeps the key; the new claim is recorded as superseded.
    Keep,
    /// Equal support: first-writer-wins, newcomer recorded as superseded.
    TieKeep,
}

pub fn adjudicate(current_support: f64, challenger_support: f64) -> Adjudication {
    // Scores evaporate between reads; equal-strength deposits made moments
    // apart differ by micro-decay. A relative tolerance keeps such claims
    // tied so arrival jitter cannot flip an adjudication.
    let eps = 1e-4 * current_support.abs().max(challenger_support.abs()).max(1.0);
    if challenger_support - current_support > eps {
        Adjudication::Supersede
    } else if (challenger_support - current_support).abs() <= eps {
        Adjudication::TieKeep
    } else {
        Adjudication::Keep
    }
}
