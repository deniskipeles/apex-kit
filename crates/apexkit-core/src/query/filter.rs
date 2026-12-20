use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Comparison and membership operators of the filter DSL.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum FilterOp {
    Eq,
    Neq,
    Gt,
    Gte,
    Lt,
    Lte,
    In,
    Nin,
    Like,
    Contains,
    Between,
    IsNull,
    NotNull,
    AnyIn,
    AllIn,
    NoneIn,
    /// Raw boolean expression, only compilable by the v2 compiler.
    Expr,
    /// Membership against a CTE / `@get()` subquery.
    InRef,
    /// Absence from a CTE / `@get()` subquery (`NOT EXISTS`, never `NOT IN`).
    NinRef,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum LogicOp {
    And,
    Or,
}

#[derive(Debug, Clone)]
pub enum FilterNode {
    Condition {
        field: String,
        op: FilterOp,
        value: Value,
    },
    Group {
        op: LogicOp,
        children: Vec<FilterNode>,
    },
    /// Matches nothing. Produced when a filter cannot be understood, so an
    /// unparsable condition denies instead of silently allowing everything.
    Never,
    Empty,
}

pub fn json_to_inline_sql(val: &Value) -> String {
    match val {
        Value::String(s) => format!("'{}'", s.replace('\'', "''")),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => {
            if *b {
                "1".to_string()
            } else {
                "0".to_string()
            }
        }
        Value::Null => "NULL".to_string(),
        Value::Array(arr) => {
            let items: Vec<String> = arr.iter().map(json_to_inline_sql).collect();
            format!("({})", items.join(","))
        }
        _ => format!("'{}'", val.to_string().replace('\'', "''")),
    }
}

/// Strips the `@record` prefixes used by policy documents.
pub fn clean_field(key: &str) -> &str {
    if let Some(rest) = key.strip_prefix("@record.data.") {
        rest
    } else if let Some(rest) = key.strip_prefix("@record.") {
        rest
    } else {
        key
    }
}

fn escape_json_path(path: &str) -> String {
    path.replace('\'', "''")
}

/// `json_extract(<alias>._data, '$.a.b')`, or the real column for system fields.
///
/// `json_extract` (not `->>`) keeps every partial expression index in
/// `_applied_indexes` usable by the query planner.
pub fn column_sql(alias: &str, field: &str) -> String {
    let clean = clean_field(field);
    match clean {
        "id" => return format!("{}._id", alias),
        "created" => return format!("{}._created", alias),
        "updated" => return format!("{}._updated", alias),
        _ => {}
    }
    format!(
        "json_extract({}._data, '$.{}')",
        alias,
        escape_json_path(clean)
    )
}

/// JSON path of a field, used by `json_each` / `json_type` emissions.
fn json_path(field: &str) -> String {
    escape_json_path(clean_field(field))
}

fn is_truthy(val: &Value) -> bool {
    match val {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(false),
        Value::String(s) => s == "true" || s == "1",
        Value::Null => false,
        _ => true,
    }
}

/// Does this operator value point at a subquery (`@ref` / `@get`)?
fn subquery_target(val: &Value) -> bool {
    let Some(obj) = val.as_object() else {
        return false;
    };
    obj.contains_key("@ref") || obj.contains_key("@get")
}

impl FilterNode {
    /// Lenient parse: an unreadable filter becomes [`FilterNode::Never`] so the
    /// query returns no rows rather than ignoring the condition.
    pub fn parse(json: &Value) -> Self {
        match Self::try_parse(json) {
            Ok(node) => node,
            Err(_) => FilterNode::Never,
        }
    }

    /// Strict parse. Unknown operators are an error, never a silent `Eq`.
    pub fn try_parse(json: &Value) -> Result<Self, String> {
        let Value::Object(map) = json else {
            return Ok(FilterNode::Empty);
        };

        let mut conditions = Vec::new();

        for (key, val) in map {
            match key.as_str() {
                "$and" | "and" | "_and" | "$or" | "or" | "_or" => {
                    let op = if key.ends_with("or") {
                        LogicOp::Or
                    } else {
                        LogicOp::And
                    };
                    let Value::Array(arr) = val else {
                        return Err(format!("'{key}' expects an array of conditions"));
                    };
                    let mut children = Vec::with_capacity(arr.len());
                    for item in arr {
                        children.push(Self::try_parse(item)?);
                    }
                    conditions.push(FilterNode::Group { op, children });
                }
                "$expr" | "_expr" => conditions.push(FilterNode::Condition {
                    field: String::new(),
                    op: FilterOp::Expr,
                    value: val.clone(),
                }),
                _ => conditions.push(Self::parse_field_condition(key, val)?),
            }
        }

        if conditions.is_empty() {
            Ok(FilterNode::Empty)
        } else if conditions.len() == 1 {
            Ok(conditions.pop().unwrap())
        } else {
            Ok(FilterNode::Group {
                op: LogicOp::And,
                children: conditions,
            })
        }
    }

    fn parse_field_condition(field: &str, val: &Value) -> Result<Self, String> {
        if let Value::Object(map) = val
            && !map.is_empty()
            && map.keys().all(|k| k.starts_with('$') || k.starts_with('_'))
        {
            let mut conditions = Vec::with_capacity(map.len());
            for (op_key, op_val) in map {
                conditions.push(Self::parse_operator(field, op_key, op_val)?);
            }
            if conditions.len() == 1 {
                return Ok(conditions.pop().unwrap());
            }
            return Ok(FilterNode::Group {
                op: LogicOp::And,
                children: conditions,
            });
        }

        Ok(FilterNode::Condition {
            field: field.to_string(),
            op: FilterOp::Eq,
            value: val.clone(),
        })
    }

    fn parse_operator(field: &str, key: &str, val: &Value) -> Result<Self, String> {
        let normalized = key.trim_start_matches(['$', '_']).to_ascii_lowercase();

        let op = match normalized.as_str() {
            "eq" => FilterOp::Eq,
            "neq" | "ne" => FilterOp::Neq,
            "gt" => FilterOp::Gt,
            "gte" => FilterOp::Gte,
            "lt" => FilterOp::Lt,
            "lte" => FilterOp::Lte,
            "in" => {
                if subquery_target(val) {
                    FilterOp::InRef
                } else {
                    FilterOp::In
                }
            }
            "nin" => {
                if subquery_target(val) {
                    FilterOp::NinRef
                } else {
                    FilterOp::Nin
                }
            }
            "like" => FilterOp::Like,
            "contains" => FilterOp::Contains,
            "between" => {
                let ok = val.as_array().map(|a| a.len() == 2).unwrap_or(false);
                if !ok {
                    return Err("'$between' expects exactly two bounds".to_string());
                }
                FilterOp::Between
            }
            "null" => {
                if is_truthy(val) {
                    FilterOp::IsNull
                } else {
                    FilterOp::NotNull
                }
            }
            "notnull" => FilterOp::NotNull,
            "anyin" => FilterOp::AnyIn,
            "allin" => FilterOp::AllIn,
            "nonein" => FilterOp::NoneIn,
            "expr" => FilterOp::Expr,
            _ => {
                return Err(format!("Unsupported filter operator '{key}'"));
            }
        };

        Ok(FilterNode::Condition {
            field: field.to_string(),
            op,
            value: val.clone(),
        })
    }

    /// Inline SQL against the `_records` alias (policies, v1 compatibility).
    pub fn to_inline_sql(&self) -> Option<String> {
        self.to_inline_sql_aliased("_records")
    }

    /// Inline SQL against an arbitrary alias. Errors render as `1=0`.
    pub fn to_inline_sql_aliased(&self, alias: &str) -> Option<String> {
        match self.try_to_inline_sql_aliased(alias) {
            Ok(sql) => sql,
            Err(_) => Some("1=0".to_string()),
        }
    }

    /// Fallible inline SQL. Used where an uncompilable policy must be reported
    /// instead of silently denying (or, worse, silently allowing).
    pub fn try_to_inline_sql_aliased(&self, alias: &str) -> Result<Option<String>, String> {
        match self {
            FilterNode::Empty => Ok(None),
            FilterNode::Never => Ok(Some("1=0".to_string())),
            FilterNode::Group { op, children } => {
                let mut parts = Vec::with_capacity(children.len());
                for child in children {
                    if let Some(sql) = child.try_to_inline_sql_aliased(alias)? {
                        parts.push(sql);
                    }
                }
                if parts.is_empty() {
                    return Ok(None);
                }
                let joiner = match op {
                    LogicOp::And => " AND ",
                    LogicOp::Or => " OR ",
                };
                Ok(Some(format!("({})", parts.join(joiner))))
            }
            FilterNode::Condition { field, op, value } => {
                inline_condition(alias, field, op, value).map(Some)
            }
        }
    }

    pub fn to_sql(&self) -> Option<(String, Vec<rusqlite::types::Value>)> {
        let mut params = Vec::new();
        let sql = self.build_sql(&mut params)?;
        Some((sql, params))
    }

    fn build_sql(&self, params: &mut Vec<rusqlite::types::Value>) -> Option<String> {
        match self {
            FilterNode::Empty => None,
            FilterNode::Never => Some("1=0".to_string()),
            FilterNode::Group { op, children } => {
                let parts: Vec<String> = children
                    .iter()
                    .filter_map(|c| c.build_sql(params))
                    .collect();

                if parts.is_empty() {
                    return None;
                }

                let joiner = match op {
                    LogicOp::And => " AND ",
                    LogicOp::Or => " OR ",
                };
                Some(format!("({})", parts.join(joiner)))
            }
            FilterNode::Condition { field, op, value } => {
                let column = column_sql("_records", field);

                match op {
                    FilterOp::In | FilterOp::Nin => {
                        let Value::Array(arr) = value else {
                            return Some("1=0".to_string());
                        };
                        if arr.is_empty() {
                            return Some(
                                if matches!(op, FilterOp::Nin) {
                                    "1=1"
                                } else {
                                    "1=0"
                                }
                                .to_string(),
                            );
                        }
                        let mut clauses = Vec::with_capacity(arr.len());
                        for v in arr {
                            let val = json_to_sql_val(v);
                            params.push(val.clone());
                            params.push(val.clone());
                            params.push(val);
                            clauses.push(format!(
                                "{} IN (?, CAST(? AS TEXT), CAST(? AS INTEGER))",
                                column
                            ));
                        }
                        let joiner = if matches!(op, FilterOp::Nin) {
                            " AND NOT "
                        } else {
                            " OR "
                        };
                        let prefix = if matches!(op, FilterOp::Nin) {
                            "NOT ("
                        } else {
                            "("
                        };
                        Some(format!("{}{})", prefix, clauses.join(joiner)))
                    }
                    FilterOp::Between => {
                        let arr = value.as_array()?;
                        let lo = json_to_sql_val(arr.first()?);
                        let hi = json_to_sql_val(arr.get(1)?);
                        // Three comparison forms, each taking (lo, hi).
                        for _ in 0..3 {
                            params.push(lo.clone());
                            params.push(hi.clone());
                        }
                        Some(format!(
                            "(({column} BETWEEN ? AND ?) OR (CAST({column} AS TEXT) BETWEEN CAST(? AS TEXT) AND CAST(? AS TEXT)) OR (CAST({column} AS REAL) BETWEEN CAST(? AS REAL) AND CAST(? AS REAL)))"
                        ))
                    }
                    FilterOp::IsNull => Some(format!("{} IS NULL", column)),
                    FilterOp::NotNull => Some(format!("{} IS NOT NULL", column)),
                    FilterOp::AnyIn | FilterOp::AllIn | FilterOp::NoneIn => {
                        let arr = value.as_array()?;
                        if arr.is_empty() {
                            return Some(
                                if matches!(op, FilterOp::AnyIn) {
                                    "1=0"
                                } else {
                                    "1=1"
                                }
                                .to_string(),
                            );
                        }
                        let path = json_path(field);
                        let placeholders = vec!["?"; arr.len()].join(", ");
                        for v in arr {
                            params.push(json_to_sql_val(v));
                        }
                        let matches = format!("value IN ({})", placeholders);
                        let count = arr.len();
                        Some(match op {
                            FilterOp::AnyIn => format!(
                                "(json_type(_records._data, '$.{path}') = 'array' AND EXISTS (SELECT 1 FROM json_each(_records._data, '$.{path}') WHERE {matches}))"
                            ),
                            FilterOp::AllIn => format!(
                                "(json_type(_records._data, '$.{path}') = 'array' AND (SELECT COUNT(DISTINCT value) FROM json_each(_records._data, '$.{path}') WHERE {matches}) = {count})"
                            ),
                            _ => format!(
                                "(json_type(_records._data, '$.{path}') IS NULL OR json_type(_records._data, '$.{path}') != 'array' OR NOT EXISTS (SELECT 1 FROM json_each(_records._data, '$.{path}') WHERE {matches}))"
                            ),
                        })
                    }
                    // Subquery membership and raw expressions need the v2 compiler.
                    FilterOp::InRef | FilterOp::NinRef | FilterOp::Expr => Some("1=0".to_string()),
                    _ => {
                        let sql_op = match op {
                            FilterOp::Eq => "=",
                            FilterOp::Neq => "!=",
                            FilterOp::Gt => ">",
                            FilterOp::Gte => ">=",
                            FilterOp::Lt => "<",
                            FilterOp::Lte => "<=",
                            FilterOp::Like | FilterOp::Contains => "LIKE",
                            _ => "=",
                        };

                        let mut final_val = json_to_sql_val(value);

                        if matches!(op, FilterOp::Contains)
                            && let Value::String(s) = value
                        {
                            final_val = rusqlite::types::Value::Text(format!("%{}%", s));
                        }

                        if matches!(op, FilterOp::Eq) {
                            params.push(final_val.clone());
                            params.push(final_val.clone());
                            params.push(final_val);
                            Some(format!(
                                "{} IN (?, CAST(? AS TEXT), CAST(? AS INTEGER))",
                                column
                            ))
                        } else if matches!(op, FilterOp::Neq) {
                            params.push(final_val.clone());
                            params.push(final_val.clone());
                            params.push(final_val);
                            Some(format!(
                                "{} NOT IN (?, CAST(? AS TEXT), CAST(? AS INTEGER))",
                                column
                            ))
                        } else {
                            params.push(final_val);
                            Some(format!("{} {} ?", column, sql_op))
                        }
                    }
                }
            }
        }
    }

    pub fn matches(&self, record_data: &Value) -> bool {
        match self {
            FilterNode::Empty => true,
            FilterNode::Never => false,
            FilterNode::Group { op, children } => match op {
                LogicOp::And => children.iter().all(|c| c.matches(record_data)),
                LogicOp::Or => children.iter().any(|c| c.matches(record_data)),
            },
            FilterNode::Condition { field, op, value } => {
                let record_val = Self::extract_json_val(record_data, field);
                Self::compare_values(record_val, op, value)
            }
        }
    }

    fn extract_json_val<'a>(data: &'a Value, path: &str) -> Option<&'a Value> {
        let mut current = data;
        for key in clean_field(path).split('.') {
            current = current.get(key)?;
        }
        Some(current)
    }

    fn compare_values(actual: Option<&Value>, op: &FilterOp, expected: &Value) -> bool {
        if matches!(op, FilterOp::IsNull) {
            return actual.is_none_or(|v| v.is_null());
        }
        if matches!(op, FilterOp::NotNull) {
            return actual.is_some_and(|v| !v.is_null());
        }

        let Some(act) = actual else {
            return match op {
                FilterOp::Neq => !expected.is_null(),
                FilterOp::NoneIn => true,
                _ => false,
            };
        };

        let act_str = value_as_str(act);

        match op {
            FilterOp::Eq => act_str == value_as_str(expected),
            FilterOp::Neq => act_str != value_as_str(expected),
            FilterOp::Gt => json_cmp(act, expected).map(|r| r > 0).unwrap_or(false),
            FilterOp::Gte => json_cmp(act, expected).map(|r| r >= 0).unwrap_or(false),
            FilterOp::Lt => json_cmp(act, expected).map(|r| r < 0).unwrap_or(false),
            FilterOp::Lte => json_cmp(act, expected).map(|r| r <= 0).unwrap_or(false),
            FilterOp::In => expected
                .as_array()
                .map(|arr| arr.iter().any(|item| value_as_str(item) == act_str))
                .unwrap_or(false),
            FilterOp::Nin => expected
                .as_array()
                .map(|arr| arr.iter().all(|item| value_as_str(item) != act_str))
                .unwrap_or(true),
            FilterOp::Between => {
                let Some(arr) = expected.as_array() else {
                    return false;
                };
                let (Some(lo), Some(hi)) = (arr.first(), arr.get(1)) else {
                    return false;
                };
                json_cmp(act, lo).map(|r| r >= 0).unwrap_or(false)
                    && json_cmp(act, hi).map(|r| r <= 0).unwrap_or(false)
            }
            FilterOp::AnyIn => {
                let (Some(actual_arr), Some(expected_arr)) = (act.as_array(), expected.as_array())
                else {
                    return false;
                };
                actual_arr.iter().any(|item| {
                    expected_arr
                        .iter()
                        .any(|e| value_as_str(e) == value_as_str(item))
                })
            }
            FilterOp::AllIn => {
                let (Some(actual_arr), Some(expected_arr)) = (act.as_array(), expected.as_array())
                else {
                    return false;
                };
                let mut wanted: Vec<String> = expected_arr.iter().map(value_as_str).collect();
                wanted.sort();
                wanted.dedup();
                wanted.iter().all(|wanted_item| {
                    actual_arr
                        .iter()
                        .any(|item| value_as_str(item) == *wanted_item)
                })
            }
            FilterOp::NoneIn => {
                let (Some(actual_arr), Some(expected_arr)) = (act.as_array(), expected.as_array())
                else {
                    return true;
                };
                !actual_arr.iter().any(|item| {
                    expected_arr
                        .iter()
                        .any(|e| value_as_str(e) == value_as_str(item))
                })
            }
            FilterOp::Contains => match (act, expected) {
                (Value::String(haystack), Value::String(needle)) => haystack.contains(needle),
                _ => false,
            },
            // Handled by the early returns above; SQL-only operators never match
            // an in-memory record.
            FilterOp::IsNull | FilterOp::NotNull => false,
            FilterOp::Like | FilterOp::Expr | FilterOp::InRef | FilterOp::NinRef => false,
        }
    }
}

fn value_as_str(val: &Value) -> String {
    match val {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => val.to_string(),
    }
}

/// Inline (literal) SQL for one condition, against `alias`.
fn inline_condition(
    alias: &str,
    field: &str,
    op: &FilterOp,
    value: &Value,
) -> Result<String, String> {
    let column = column_sql(alias, field);
    let path = json_path(field);

    match op {
        FilterOp::Expr => Err("'$expr' requires the v2 compiler".to_string()),
        FilterOp::InRef | FilterOp::NinRef => {
            Err("subquery membership requires the v2 compiler".to_string())
        }
        FilterOp::IsNull => Ok(format!("{} IS NULL", column)),
        FilterOp::NotNull => Ok(format!("{} IS NOT NULL", column)),
        FilterOp::Between => {
            let arr = value
                .as_array()
                .ok_or_else(|| "'$between' expects two bounds".to_string())?;
            if arr.len() != 2 {
                return Err("'$between' expects exactly two bounds".to_string());
            }
            let lo = json_to_inline_sql(&arr[0]);
            let hi = json_to_inline_sql(&arr[1]);
            Ok(format!(
                "(({column} BETWEEN {lo} AND {hi}) OR (CAST({column} AS REAL) BETWEEN CAST({lo} AS REAL) AND CAST({hi} AS REAL)) OR (CAST({column} AS TEXT) BETWEEN CAST({lo} AS TEXT) AND CAST({hi} AS TEXT)))"
            ))
        }
        FilterOp::AnyIn | FilterOp::AllIn | FilterOp::NoneIn => {
            let arr = value
                .as_array()
                .ok_or_else(|| format!("'{op:?}' expects an array"))?;
            if arr.is_empty() {
                return Ok(if matches!(op, FilterOp::AnyIn) {
                    "1=0".to_string()
                } else {
                    "1=1".to_string()
                });
            }
            let list = arr
                .iter()
                .map(json_to_inline_sql)
                .collect::<Vec<_>>()
                .join(", ");
            let mut deduped = arr.iter().map(value_as_str).collect::<Vec<_>>();
            deduped.sort();
            deduped.dedup();
            let matches = format!("value IN ({})", list);
            Ok(match op {
                FilterOp::AnyIn => format!(
                    "(json_type({alias}._data, '$.{path}') = 'array' AND EXISTS (SELECT 1 FROM json_each({alias}._data, '$.{path}') WHERE {matches}))"
                ),
                FilterOp::AllIn => format!(
                    "(json_type({alias}._data, '$.{path}') = 'array' AND (SELECT COUNT(DISTINCT value) FROM json_each({alias}._data, '$.{path}') WHERE {matches}) = {})",
                    deduped.len()
                ),
                _ => format!(
                    "(json_type({alias}._data, '$.{path}') IS NULL OR json_type({alias}._data, '$.{path}') != 'array' OR NOT EXISTS (SELECT 1 FROM json_each({alias}._data, '$.{path}') WHERE {matches}))"
                ),
            })
        }
        FilterOp::In | FilterOp::Nin => {
            let arr = value
                .as_array()
                .ok_or_else(|| format!("'{op:?}' expects an array"))?;
            if arr.is_empty() {
                return Ok(if matches!(op, FilterOp::Nin) {
                    "1=1".to_string()
                } else {
                    "1=0".to_string()
                });
            }
            let is_nin = matches!(op, FilterOp::Nin);
            let clauses: Vec<String> = arr
                .iter()
                .map(|v| {
                    let literal = json_to_inline_sql(v);
                    // Comparing against the raw, text and integer forms keeps
                    // JSONB-extracted values comparable with any literal type.
                    let membership = format!(
                        "{} IN ({}, CAST({} AS TEXT), CAST({} AS INTEGER))",
                        column, literal, literal, literal
                    );
                    if is_nin {
                        format!("NOT ({})", membership)
                    } else {
                        membership
                    }
                })
                .collect();
            let joiner = if is_nin { " AND " } else { " OR " };
            Ok(format!("({})", clauses.join(joiner)))
        }
        _ => {
            let sql_op = match op {
                FilterOp::Eq => "=",
                FilterOp::Neq => "!=",
                FilterOp::Gt => ">",
                FilterOp::Gte => ">=",
                FilterOp::Lt => "<",
                FilterOp::Lte => "<=",
                FilterOp::Like | FilterOp::Contains => "LIKE",
                _ => "=",
            };

            let literal = if matches!(op, FilterOp::Contains) && value.is_string() {
                format!(
                    "%{}%",
                    value.as_str().unwrap_or_default().replace('\'', "''")
                )
            } else {
                json_to_inline_sql(value)
            };

            match op {
                FilterOp::Eq => Ok(format!(
                    "{} IN ({}, CAST({} AS TEXT), CAST({} AS INTEGER))",
                    column, literal, literal, literal
                )),
                FilterOp::Neq => Ok(format!(
                    "{} NOT IN ({}, CAST({} AS TEXT), CAST({} AS INTEGER))",
                    column, literal, literal, literal
                )),
                _ => Ok(format!("{} {} {}", column, sql_op, literal)),
            }
        }
    }
}

pub fn json_to_sql_val(v: &Value) -> rusqlite::types::Value {
    match v {
        Value::String(s) => rusqlite::types::Value::Text(s.clone()),
        Value::Number(n) => rusqlite::types::Value::Real(n.as_f64().unwrap_or(0.0)),
        Value::Bool(b) => rusqlite::types::Value::Integer(if *b { 1 } else { 0 }),
        Value::Null => rusqlite::types::Value::Null,
        _ => rusqlite::types::Value::Text(v.to_string()),
    }
}

fn json_cmp(a: &Value, b: &Value) -> Option<i32> {
    if let (Some(n1), Some(n2)) = (a.as_f64(), b.as_f64()) {
        if n1 < n2 {
            return Some(-1);
        }
        if n1 > n2 {
            return Some(1);
        }
        return Some(0);
    }
    if let (Some(s1), Some(s2)) = (a.as_str(), b.as_str()) {
        return Some(s1.cmp(s2) as i32);
    }
    None
}
