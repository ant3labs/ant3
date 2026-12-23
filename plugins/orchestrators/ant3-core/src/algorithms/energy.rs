/// One energy unit per input or output token. Cache usage is reported
/// separately and does not change the task budget.
pub fn usage_cost(input: u64, output: u64, _cached_input: Option<u64>) -> i64 {
    input.saturating_add(output).min(i64::MAX as u64) as i64
}
