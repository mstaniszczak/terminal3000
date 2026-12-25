//! Summaries of timing samples.

#[derive(Debug, PartialEq)]
pub struct Summary {
    pub avg: f64,
    pub p50: f64,
    pub p95: f64,
    pub max: f64,
}

impl Summary {
    /// Nearest-rank percentiles. Sorts `samples`. Returns `None` when empty.
    pub fn of(samples: &mut [f64]) -> Option<Self> {
        if samples.is_empty() {
            return None;
        }
        samples.sort_by(f64::total_cmp);
        let rank = |percent: usize| samples[(samples.len() * percent).div_ceil(100) - 1];
        Some(Self {
            avg: samples.iter().sum::<f64>() / samples.len() as f64,
            p50: rank(50),
            p95: rank(95),
            max: samples[samples.len() - 1],
        })
    }

    pub fn json(&self) -> String {
        format!(
            "{{\"avg\":{:.3},\"p50\":{:.3},\"p95\":{:.3},\"max\":{:.3}}}",
            self.avg, self.p50, self.p95, self.max
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_rank_percentiles() {
        let mut samples: Vec<f64> = (1..=20).rev().map(f64::from).collect();
        let summary = Summary::of(&mut samples).expect("not empty");
        assert_eq!(
            summary,
            Summary {
                avg: 10.5,
                p50: 10.0,
                p95: 19.0,
                max: 20.0
            }
        );
    }

    #[test]
    fn empty_has_no_summary() {
        assert!(Summary::of(&mut []).is_none());
    }
}
