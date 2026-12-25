//! The one-line JSON the program prints its findings in.

use std::fmt::Write;

/// A flat JSON object built field by field. Keys are program constants.
#[derive(Debug, Default)]
pub struct Json(String);

impl Json {
    pub fn kind(kind: &str) -> Self {
        let mut json = Self::default();
        json.text("kind", kind);
        json
    }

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

    pub fn list<'a>(&mut self, key: &str, values: impl Iterator<Item = &'a str>) -> &mut Self {
        let items: Vec<String> = values.map(quoted).collect();
        self.raw(key, format_args!("[{}]", items.join(",")))
    }

    /// An array of values that already are valid JSON.
    pub fn array(&mut self, key: &str, values: impl Iterator<Item = String>) -> &mut Self {
        let items: Vec<String> = values.collect();
        self.raw(key, format_args!("[{}]", items.join(",")))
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
    fn builds_an_escaped_object() {
        let mut json = Json::kind("k");
        json.raw("n", 1)
            .text("s", "a\"b\\c\n")
            .list("l", ["x"].into_iter())
            .array("a", ["1".to_owned(), "{}".to_owned()].into_iter());
        assert_eq!(
            json.finish(),
            "{\"kind\":\"k\",\"n\":1,\"s\":\"a\\\"b\\\\c\\u000a\",\"l\":[\"x\"],\"a\":[1,{}]}"
        );
        assert_eq!(Json::default().finish(), "{}");
    }
}
