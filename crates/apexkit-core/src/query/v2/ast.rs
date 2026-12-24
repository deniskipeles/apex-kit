//! ApexQuery v2 abstract syntax tree.
//!
//! The v2 shape is a superset of v1: it adds named CTEs (including recursive
//! ones), relation/lateral expands, grouping, aggregations, window functions and
//! an expression language. [`is_v2_query`] decides which compiler a payload is
//! routed to, so existing v1 payloads keep their exact behaviour.

use crate::auth::Claims;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// How a query reached the engine. Never deserialized from request JSON: it is
/// a Rust-side argument, so an HTTP caller can never grant itself `@raw` access
/// or skip row-level security.
#[derive(Debug, Clone)]
pub enum QueryExecMode {
    /// `POST /api/v1/query` and the legacy `/collections/{id}/query` wrapper.
    HttpApi { claims: Option<Claims> },
    /// Policy subqueries (`@get()` inside `auth/policies.rs`).
    PolicySubquery,
    /// QuickJS `$db.query()` / `$root.db.query()`. The only mode that allows
    /// `@raw`, and still limited to read-only statements.
    TrustedScript,
}

impl QueryExecMode {
    pub fn allow_raw(&self) -> bool {
        matches!(self, QueryExecMode::TrustedScript)
    }

    /// Scripts run with database privileges, so they see every row.
    pub fn bypass_rls(&self) -> bool {
        matches!(self, QueryExecMode::TrustedScript)
    }

    pub fn claims(&self) -> Option<&Claims> {
        match self {
            QueryExecMode::HttpApi { claims } => claims.as_ref(),
            _ => None,
        }
    }

    pub fn is_admin(&self) -> bool {
        match self {
            QueryExecMode::TrustedScript => true,
            _ => self.claims().map(|c| c.role == "admin").unwrap_or(false),
        }
    }

    /// System tables (`_`-prefixed or `system: true`) require admin or a script.
    pub fn allow_system_tables(&self) -> bool {
        self.is_admin()
    }
}

/// Structural v2 detector. Any v2-only key, or a `from`/`select` given as an
/// object (`@ref`, `@values`, aliased select), means the payload is v2.
pub fn is_v2_query(val: &Value) -> bool {
    let Some(obj) = val.as_object() else {
        return false;
    };

    const V2_KEYS: &[&str] = &[
        "params",
        "queries",
        "expand",
        "aggregate",
        "having",
        "window",
        "groupBy",
        "group_by",
        "orderBy",
        "order_by",
        "distinct",
        "collection",
        "filter",
    ];

    if V2_KEYS.iter().any(|k| obj.contains_key(*k)) {
        return true;
    }

    obj.get("from").is_some_and(|v| v.is_object())
        || obj.get("select").is_some_and(|v| v.is_object())
}

/// A complete v2 query block.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct V2Query {
    /// Values usable as `{"@param": "name"}` anywhere an expression is allowed.
    #[serde(default)]
    pub params: IndexMap<String, Value>,

    /// Named CTEs. They may reference each other; the compiler sorts them.
    #[serde(default)]
    pub queries: IndexMap<String, CteDefinition>,

    #[serde(alias = "from")]
    pub collection: SourceRef,

    /// Direct access to a system table instead of a collection.
    #[serde(default)]
    pub system: bool,

    #[serde(default)]
    pub expand: IndexMap<String, ExpandSpec>,

    #[serde(default)]
    pub select: SelectSpec,

    #[serde(alias = "where")]
    pub filter: Option<Value>,

    #[serde(default, alias = "group_by", alias = "groupBy")]
    pub group_by: Vec<GroupByKey>,

    #[serde(default)]
    pub aggregate: IndexMap<String, AggExpr>,

    /// Filter over group keys and aggregate aliases.
    pub having: Option<Value>,

    #[serde(default)]
    pub window: IndexMap<String, WindowSpec>,

    #[serde(default)]
    pub distinct: bool,

    #[serde(default, alias = "sort", alias = "orderBy")]
    pub order_by: Option<OrderBySpec>,

    pub limit: Option<u64>,
    pub offset: Option<u64>,

    /// v1 post-processing steps, kept for callers migrating incrementally.
    #[serde(default)]
    pub pipeline: Vec<crate::query::processor::PipelineStep>,
}

/// Where a query block reads from.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged)]
pub enum SourceRef {
    Collection(String),
    Ref {
        #[serde(rename = "@ref")]
        name: String,
    },
    Values {
        #[serde(rename = "@values")]
        rows: Vec<Vec<Value>>,
    },
}

impl SourceRef {
    /// Name of the referenced CTE, if this source is a `@ref`.
    pub fn referenced_cte(&self) -> Option<&str> {
        match self {
            SourceRef::Ref { name } => Some(name.as_str()),
            _ => None,
        }
    }

    pub fn collection_name(&self) -> Option<&str> {
        match self {
            SourceRef::Collection(name) => Some(name.as_str()),
            _ => None,
        }
    }
}

/// One named CTE. Directives come first so an untagged deserializer does not
/// mistake `{"@recursive": ...}` for an ordinary query block.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged)]
pub enum CteDefinition {
    Recursive {
        #[serde(rename = "@recursive")]
        spec: Box<RecursiveCte>,
    },
    UnionAll {
        #[serde(rename = "@unionAll")]
        spec: SetOpSpec,
    },
    Union {
        #[serde(rename = "@union")]
        spec: SetOpSpec,
    },
    Intersect {
        #[serde(rename = "@intersect")]
        spec: SetOpSpec,
    },
    Except {
        #[serde(rename = "@except")]
        spec: SetOpSpec,
    },
    Query(Box<V2Query>),
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RecursiveCte {
    #[serde(default, rename = "unionAll", alias = "union_all")]
    pub union_all: bool,
    pub base: Box<V2Query>,
    pub step: Box<RecursiveStepQuery>,
}

/// The recursive arm. `join.collection` must name the CTE being defined; the
/// self-reference is ignored by cycle detection.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RecursiveStepQuery {
    pub collection: String,
    pub select: SelectSpec,
    pub filter: Option<Value>,
    pub join: StepJoin,
    pub limit: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct StepJoin {
    pub collection: String,
    pub on: IndexMap<String, Value>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SetOpSpec {
    pub branches: Vec<V2Query>,
}

/// `expand` entry: a declared relation, or a correlated lateral query.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged)]
pub enum ExpandSpec {
    Lateral {
        #[serde(rename = "@lateral")]
        query: Box<V2Query>,
    },
    Relation(ExpandRelation),
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ExpandRelation {
    /// `true` joins with INNER JOIN, so parents without a match disappear.
    #[serde(default)]
    pub required: bool,
    /// `output_name -> field_on_target`
    #[serde(default)]
    pub select: IndexMap<String, String>,
    pub filter: Option<Value>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged)]
pub enum GroupByKey {
    Field(String),
    Expr {
        expr: Value,
        #[serde(rename = "as")]
        alias: String,
    },
}

impl GroupByKey {
    pub fn output_name(&self) -> String {
        match self {
            GroupByKey::Field(name) => name.rsplit('.').next().unwrap_or(name).to_string(),
            GroupByKey::Expr { alias, .. } => alias.clone(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged)]
pub enum AggExpr {
    Sum {
        #[serde(rename = "$sum")]
        expr: Value,
    },
    Avg {
        #[serde(rename = "$avg")]
        expr: Value,
    },
    Min {
        #[serde(rename = "$min")]
        expr: Value,
    },
    Max {
        #[serde(rename = "$max")]
        expr: Value,
    },
    Count {
        #[serde(rename = "$count")]
        expr: Value,
    },
    CountDistinct {
        #[serde(rename = "$countDistinct")]
        expr: Value,
    },
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct WindowSpec {
    #[serde(rename = "fn")]
    pub func: String,
    pub field: Option<String>,
    /// Only read when `func == "custom"`: evaluated in an outer projection so it
    /// can reference other window outputs (`prev_month`).
    pub expr: Option<Value>,
    #[serde(default, rename = "partitionBy", alias = "partition_by")]
    pub partition_by: Vec<String>,
    #[serde(default, rename = "orderBy", alias = "order_by")]
    pub order_by: Vec<IndexMap<String, String>>,
    pub frame: Option<WindowFrame>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct WindowFrame {
    pub preceding: Option<u64>,
    pub following: Option<u64>,
}

/// Projection: either a list of fields, or `output_name -> expression`.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged)]
pub enum SelectSpec {
    List(Vec<String>),
    Map(IndexMap<String, ExprNode>),
}

impl Default for SelectSpec {
    fn default() -> Self {
        SelectSpec::List(Vec::new())
    }
}

impl SelectSpec {
    pub fn is_empty(&self) -> bool {
        match self {
            SelectSpec::List(list) => list.is_empty(),
            SelectSpec::Map(map) => map.is_empty(),
        }
    }
}

/// `"-views,title"` or `[{"month": "asc"}]`.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged)]
pub enum OrderBySpec {
    Compact(String),
    Explicit(Vec<IndexMap<String, String>>),
}

/// Expression node: bare field, `@` directive, or literal.
///
/// Order matters for untagged deserialization: `Literal(Value)` accepts any
/// JSON, so it has to be tried last or directives would become opaque literals.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged)]
pub enum ExprNode {
    Field(String),
    Directive(Directive),
    Literal(Value),
}

/// The directive vocabulary. Each variant is a single-key object.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged)]
pub enum Directive {
    Literal {
        #[serde(rename = "@literal")]
        value: Value,
    },
    Col {
        #[serde(rename = "@col")]
        path: String,
    },
    Param {
        #[serde(rename = "@param")]
        name: String,
    },
    Func {
        #[serde(rename = "@fn")]
        spec: FnSpec,
    },
    Case {
        #[serde(rename = "@case")]
        spec: CaseSpec,
    },
    Cast {
        #[serde(rename = "@cast")]
        spec: CastSpec,
    },
    Scalar {
        #[serde(rename = "@scalar")]
        spec: ScalarSpec,
    },
    Exists {
        #[serde(rename = "@exists")]
        spec: ExistsSpec,
    },
    Raw {
        #[serde(rename = "@raw")]
        spec: RawSpec,
    },
    Get {
        #[serde(rename = "@get")]
        spec: ScalarSpec,
    },
    Ref {
        #[serde(rename = "@ref")]
        reference: String,
    },
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct FnSpec {
    pub name: String,
    #[serde(default)]
    pub args: Vec<Value>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CaseSpec {
    #[serde(default)]
    pub cases: Vec<CaseBranch>,
    #[serde(rename = "else")]
    pub else_expr: Option<Value>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CaseBranch {
    pub when: Value,
    pub then: Value,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CastSpec {
    pub to: String,
    pub value: Value,
}

/// `@scalar` / `@get`: a correlated single-value subquery.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ScalarSpec {
    pub collection: String,
    pub field: Option<String>,
    pub filter: Option<Value>,
    #[serde(default, rename = "orderBy", alias = "order_by")]
    pub order_by: Option<OrderBySpec>,
    pub limit: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ExistsSpec {
    pub collection: String,
    pub filter: Option<Value>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RawSpec {
    pub sql: String,
    #[serde(default)]
    pub params: Vec<Value>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn v1_payload_is_not_v2() {
        assert!(!is_v2_query(&json!({
            "from": "posts",
            "select": ["title"],
            "sort": "-views"
        })));
        assert!(!is_v2_query(&json!({
            "from": "posts",
            "select": [{ "fn": "sum", "field": "views", "as": "total" }]
        })));
    }

    #[test]
    fn v2_markers_are_detected() {
        assert!(is_v2_query(&json!({ "collection": "orders" })));
        assert!(is_v2_query(&json!({ "from": { "@ref": "x" } })));
        assert!(is_v2_query(
            &json!({ "from": "orders", "select": { "a": "b" } })
        ));
        assert!(is_v2_query(&json!({ "from": "orders", "groupBy": ["a"] })));
    }

    #[test]
    fn parses_a_minimal_block() {
        let q: V2Query = serde_json::from_value(json!({
            "collection": "orders",
            "select": { "order_id": "id" },
            "orderBy": [{ "order_id": "asc" }],
            "limit": 5
        }))
        .unwrap();
        assert!(matches!(q.collection, SourceRef::Collection(_)));
        assert_eq!(q.limit, Some(5));
        assert!(matches!(q.select, SelectSpec::Map(_)));
    }

    #[test]
    fn camel_case_keys_are_accepted() {
        // The documented wire format is camelCase; snake_case stays accepted for
        // Rust callers building the AST directly.
        let q: V2Query = serde_json::from_value(json!({
            "collection": "orders",
            "groupBy": ["tier"],
            "orderBy": [{ "tier": "desc" }]
        }))
        .unwrap();
        assert_eq!(q.group_by.len(), 1);
        assert!(q.order_by.is_some());

        let windowed: V2Query = serde_json::from_value(json!({
            "collection": "orders",
            "window": {
                "prev": {
                    "fn": "lag",
                    "field": "revenue",
                    "partitionBy": ["tier"],
                    "orderBy": [{ "month": "asc" }]
                }
            }
        }))
        .unwrap();
        let window = &windowed.window["prev"];
        assert_eq!(window.partition_by.len(), 1);
        assert_eq!(window.order_by.len(), 1);
    }

    #[test]
    fn parses_directive_expressions() {
        let q: V2Query = serde_json::from_value(json!({
            "collection": "orders",
            "select": {
                "band": {
                    "@case": {
                        "cases": [{ "when": { "total": { "$lt": 5 } }, "then": "small" }],
                        "else": "big"
                    }
                },
                "cents": {
                    "@cast": {
                        "to": "integer",
                        "value": { "@fn": { "name": "mul", "args": ["total", 100] } }
                    }
                }
            }
        }))
        .unwrap();
        let SelectSpec::Map(map) = &q.select else {
            panic!("expected map select");
        };
        assert!(matches!(
            map["band"],
            ExprNode::Directive(Directive::Case { .. })
        ));
        assert!(matches!(
            map["cents"],
            ExprNode::Directive(Directive::Cast { .. })
        ));
    }

    #[test]
    fn expand_distinguishes_lateral_from_relation() {
        let q: V2Query = serde_json::from_value(json!({
            "collection": "orders",
            "expand": {
                "customer": { "select": { "tier": "tier" } },
                "recent": { "@lateral": { "collection": "orders", "limit": 3 } }
            }
        }))
        .unwrap();
        assert!(matches!(q.expand["customer"], ExpandSpec::Relation(_)));
        assert!(matches!(q.expand["recent"], ExpandSpec::Lateral { .. }));
    }

    #[test]
    fn exec_mode_is_not_derived_from_json() {
        // TrustedScript is only reachable from Rust; JSON has no way to ask for it.
        let mode = QueryExecMode::HttpApi { claims: None };
        assert!(!mode.allow_raw());
        assert!(!mode.bypass_rls());
        assert!(!mode.allow_system_tables());
    }

    /// Every `json` block in the query-engine guide is a payload users copy, so
    /// each one must deserialize. Response examples (arrays) and the error body
    /// are skipped by shape.
    #[test]
    fn documented_examples_parse() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/guides/query-engine.md");
        let doc = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));

        let mut checked = 0;
        for block in doc.split("```json").skip(1) {
            let Some((body, _)) = block.split_once("```") else {
                panic!("unterminated json block in {}", path.display());
            };
            let body = body.trim();
            if body.starts_with('[') || body.contains("\"error\":") {
                continue;
            }
            serde_json::from_str::<V2Query>(body)
                .unwrap_or_else(|e| panic!("documented example does not parse: {e}\n{body}"));
            checked += 1;
        }

        assert!(
            checked >= 25,
            "guide lost its examples: only {checked} parsed"
        );
    }
}
