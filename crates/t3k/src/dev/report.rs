//! Summaries of timing samples and the one-line JSON they are printed in.

use std::fmt::Write;

#[derive(Debug, PartialEq)]
pub struct Summary {
    pub avg: f64,
    pub min: f64,
    pub p50: f64,
    pub p95: f64,
    pub p99: f64,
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
            min: samples[0],
            p50: rank(50),
            p95: rank(95),
            p99: rank(99),
            max: samples[samples.len() - 1],
        })
    }

    pub fn json(&self) -> String {
        format!(
            "{{\"avg\":{:.3},\"min\":{:.3},\"p50\":{:.3},\"p95\":{:.3},\"p99\":{:.3},\"max\":{:.3}}}",
            self.avg, self.min, self.p50, self.p95, self.p99, self.max
        )
    }
}

/// A flat JSON object built field by field. Keys are program constants.
#[derive(Debug, Default)]
pub struct Json(String);

impl Json {
    /// Adds a value that already is valid JSON.
    pub fn raw(&mut self, key: &str, value: impl std::fmt::Display) -> &mut Self {
        let separator = if self.0.is_empty() { '{' } else { ',' };
        // Writing into a String cannot fail.
        let _ = write!(self.0, "{separator}\"{key}\":{value}");
        self
    }

    pub fn ms(&mut self, key: &str, value: f64) -> &mut Self {
        self.raw(key, format_args!("{value:.3}"))
    }

    pub fn text(&mut self, key: &str, value: &str) -> &mut Self {
        self.raw(key, quoted(value))
    }

    pub fn list<'a>(&mut self, key: &str, values: impl IntoIterator<Item = &'a str>) -> &mut Self {
        let values: Vec<String> = values.into_iter().map(quoted).collect();
        self.raw(key, format_args!("[{}]", values.join(",")))
    }

    pub fn finish(&self) -> String {
        if self.0.is_empty() {
            "{}".to_owned()
        } else {
            format!("{}}}", self.0)
        }
    }
}

fn quoted(value: &str) -> String {
    let mut out = String::from("\"");
    for ch in value.chars() {
        match ch {
            '"' | '\\' => {
                out.push('\\');
                out.push(ch);
            }
            c if c < ' ' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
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
                min: 1.0,
                p50: 10.0,
                p95: 19.0,
                p99: 20.0,
                max: 20.0
            }
        );
        // 200 keys: the 99th percentile is the third largest.
        let mut samples: Vec<f64> = (1..=200).map(f64::from).collect();
        let summary = Summary::of(&mut samples).expect("not empty");
        assert_eq!(
            (summary.p50, summary.p95, summary.p99),
            (100.0, 190.0, 198.0)
        );
    }

    #[test]
    fn single_sample_is_every_percentile() {
        let summary = Summary::of(&mut [3.0]).expect("not empty");
        assert_eq!((summary.p50, summary.p95, summary.max), (3.0, 3.0, 3.0));
        assert!(Summary::of(&mut []).is_none());
    }

    #[test]
    fn json_escapes_strings() {
        let mut json = Json::default();
        json.raw("n", 1).text("s", "a\"b\\c\n");
        assert_eq!(json.finish(), "{\"n\":1,\"s\":\"a\\\"b\\\\c\\u000a\"}");
        assert_eq!(Json::default().finish(), "{}");
        let mut json = Json::default();
        json.list("l", ["a", "\""]).list("e", []);
        assert_eq!(json.finish(), "{\"l\":[\"a\",\"\\\"\"],\"e\":[]}");
    }
}
