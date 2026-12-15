//! A statement assembled from fragments, with its positional parameters kept
//! in step with the `?` placeholders.

use rusqlite::types::Value;
use rusqlite::{params_from_iter, Connection, Row};

#[derive(Default)]
pub(crate) struct Sql {
    pub text: String,
    pub params: Vec<Value>,
}

impl Sql {
    pub fn new(text: &str) -> Self {
        Sql {
            text: text.to_owned(),
            params: Vec::new(),
        }
    }

    pub fn push(&mut self, text: &str) -> &mut Self {
        self.text.push_str(text);
        self
    }

    /// Appends `text`, which holds exactly one `?`, and binds `value` to it.
    pub fn bind(&mut self, text: &str, value: impl Into<Value>) -> &mut Self {
        debug_assert_eq!(text.matches('?').count(), 1, "{text}");
        self.text.push_str(text);
        self.params.push(value.into());
        self
    }

    /// Binds `value` to the next placeholder already in the text.
    pub fn with(mut self, value: impl Into<Value>) -> Self {
        self.params.push(value.into());
        self
    }

    pub fn rows<T>(
        &self,
        conn: &Connection,
        map: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<Vec<T>> {
        let mut stmt = conn.prepare(&self.text)?;
        let rows = stmt.query_map(params_from_iter(&self.params), map)?;
        rows.collect()
    }

    /// The `EXPLAIN QUERY PLAN` detail lines, for tests that pin index use.
    #[cfg(test)]
    pub fn plan(&self, conn: &Connection) -> Vec<String> {
        let explain = Sql {
            text: format!("EXPLAIN QUERY PLAN {}", self.text),
            params: self.params.clone(),
        };
        explain.rows(conn, |r| r.get::<_, String>(3)).unwrap()
    }
}

/// Fails when a plan reads a whole library table instead of an index or FTS.
#[cfg(test)]
pub(crate) fn assert_no_full_scan(plan: &[String]) {
    for line in plan {
        let full = line.starts_with("SCAN ")
            && !line.starts_with("SCAN (subquery")
            && !line.contains("USING INDEX")
            && !line.contains("USING COVERING INDEX")
            && !line.contains("VIRTUAL TABLE");
        assert!(!full, "full table scan in plan: {plan:#?}");
    }
}
