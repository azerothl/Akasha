//! Non-overlapping worker phases. Do not retain prompts, formulas, intermediate
//! bytes or user labels. The final transaction and API polling are external.
use std::time::Instant;

#[derive(Default)]
pub(super) struct Stages {
    mark: Option<Instant>,
    micros: [u64; 5],
    pub reason: Option<&'static str>,
    pub repeated: bool,
    pub calculation: bool,
    pub verified_expression: bool,
}

impl Stages {
    pub fn start() -> Self {
        Self {
            mark: Some(Instant::now()),
            ..Default::default()
        }
    }

    fn elapsed(&mut self, phase: usize) {
        let now = Instant::now();
        if let Some(last) = self.mark.replace(now) {
            self.micros[phase] += now.duration_since(last).as_micros() as u64;
        }
    }

    pub fn begin_call(&mut self, number: u32) {
        self.elapsed(if number == 1 { 0 } else { 2 });
    }

    pub fn end_call(&mut self, number: u32) {
        self.elapsed(if number == 1 { 1 } else { 3 });
    }

    pub fn report(mut self, calls: u32, dispatch_ms: Option<u64>) -> serde_json::Value {
        self.elapsed(if calls == 0 { 0 } else { 4 });
        let [prepare, first, review, repair, finish] = self.micros;
        serde_json::json!({
            "dispatch_ms":dispatch_ms, "prepare_us":prepare, "first_us":first,
            "review_us":review, "repair_us":repair, "finish_us":finish,
            "retry_reason":self.reason, "repeated_defect":self.repeated,
            "calculation_offered":self.calculation,
            "expression_checked":self.verified_expression
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn idle_stages_do_not_absorb_work_from_other_paths() {
        let idle = Stages::start().report(0, None);
        for k in ["first_us", "review_us", "repair_us", "finish_us"] {
            assert_eq!(idle[k], 0);
        }
        let mut single = Stages::start();
        single.begin_call(1);
        single.end_call(1);
        let done = single.report(1, Some(12));
        assert_eq!(done["dispatch_ms"], 12);
        assert_eq!(done["repair_us"], 0);
        assert_eq!(done["review_us"], 0);
        assert_eq!(done["retry_reason"], serde_json::Value::Null);
    }
}
