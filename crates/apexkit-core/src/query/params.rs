//! Named-parameter collection for compiled queries.
//!
//! SQLite statements are compiled with `:p0`, `:p1`, ... placeholders instead of
//! positional `?`. Binding by name means the value list can never drift out of
//! order relative to the SQL text, no matter how many CTEs, joins and subqueries
//! a query compiles to.

use serde_json::Value;

/// Ordered bag of named parameters (`:p0`, `:p1`, ...).
#[derive(Debug, Default, Clone)]
pub struct ParamBag {
    pub values: Vec<(String, rusqlite::types::Value)>,
}

impl ParamBag {
    pub fn new() -> Self {
        Self { values: Vec::new() }
    }

    /// Registers a value and returns the placeholder that refers to it.
    pub fn bind(&mut self, value: rusqlite::types::Value) -> String {
        let name = format!(":p{}", self.values.len());
        self.values.push((name.clone(), value));
        name
    }

    /// Registers a JSON value, mapping it to the closest SQLite type.
    pub fn bind_json(&mut self, value: &Value) -> String {
        self.bind(crate::query::filter::json_to_sql_val(value))
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// View of the bag usable with `rusqlite::Statement::query`.
    pub fn named(&self) -> Vec<(&str, &dyn rusqlite::ToSql)> {
        self.values
            .iter()
            .map(|(name, value)| (name.as_str(), value as &dyn rusqlite::ToSql))
            .collect()
    }
}
