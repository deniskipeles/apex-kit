//! ApexQuery v2 compiler.
//!
//! One compiler serves the HTTP endpoints, policy subqueries and QuickJS
//! scripts. Everything that differs between those callers is expressed by
//! [`QueryExecMode`], which is a Rust argument and never deserialized from
//! request JSON.
//!
//! Compilation happens in two phases:
//!
//! 1. An async preparation phase resolves collections and compiles the read
//!    policy of every collection the query touches into a SQL *template* with an
//!    `{ALIAS}` placeholder. Compiling once per collection (instead of once per
//!    use) is what makes the second phase synchronous.
//! 2. A synchronous phase emits SQLite SQL with named parameters (`:p0`, ...).

use super::ast::*;
use crate::database::models::data::Collection;
use crate::database::models::schema::{CollectionSchema, FieldType, RelationType};
use crate::database::traits::Db;
use crate::query::filter::{self, FilterNode, FilterOp, LogicOp};
use crate::query::params::ParamBag;
use crate::query::processor::PipelineStep;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// Request bodies above this size are rejected before parsing.
pub const MAX_PAYLOAD_BYTES: usize = 131_072;
/// Upper bound on named CTEs in one request.
pub const MAX_CTES: usize = 32;
/// Hard row cap applied to every block, so no query can stream unbounded rows.
pub const MAX_ROWS: u64 = 10_000;
const MAX_BLOCK_DEPTH: usize = 32;

/// System tables an admin token (or a script) may read directly.
const SYSTEM_TABLES: &[&str] = &[
    "_ai_actions",
    "_ai_sessions",
    "_api_keys_v2",
    "_applied_indexes",
    "_collections",
    "_audit_logs",
    "_plugins",
    "_relation_fields",
    "_relations",
    "_scripts",
    "_storage_files",
    "_system_logs",
    "_templates",
    "_tenants",
];

/// Tables that must never be reachable through the query API, not even for
/// admins: they hold credentials, the schema of the database itself, or the raw
/// row store whose access must go through a collection's policy.
const FORBIDDEN_TABLES: &[&str] = &[
    "_records",
    "auth_identities",
    "auth_tokens",
    "sqlite_master",
    "sqlite_schema",
    "sqlite_temp_master",
    "users",
];

/// Where a column lives: a `_records` row (fields in JSONB `_data`) or a stage /
/// system table with real columns.
#[derive(Debug, Clone)]
pub struct SqlSource {
    pub alias: String,
    pub json: bool,
}

impl SqlSource {
    pub fn new(alias: impl Into<String>, json: bool) -> Self {
        Self {
            alias: alias.into(),
            json,
        }
    }
}

/// Resolution context for field references inside one query block.
#[derive(Debug, Clone, Default)]
pub struct FieldCtx {
    pub base: Option<SqlSource>,
    /// Relation expands that were joined, addressable as `alias.field`.
    pub expands: HashMap<String, SqlSource>,
    /// Numeric-typed fields of the base collection (`Number`, `Relation`, `Owner`).
    pub numeric: HashSet<String>,
    /// Numeric-typed fields of each joined expand target.
    pub expand_numeric: HashMap<String, HashSet<String>>,
    /// Known output columns, when the source is a stage rather than a collection.
    pub columns: Option<HashSet<String>>,
    /// Collection name behind the base source, when there is one.
    pub collection: Option<String>,
}

impl FieldCtx {
    pub fn new(source: SqlSource) -> Self {
        Self {
            base: Some(source),
            ..Default::default()
        }
    }

    fn source(&self) -> Result<&SqlSource, String> {
        self.base
            .as_ref()
            .ok_or_else(|| "no source in scope".to_string())
    }
}

/// A compiled `SELECT` usable as a derived table.
#[derive(Debug, Clone)]
pub struct Block {
    pub sql: String,
    /// Whether the block still exposes the JSONB `data` column.
    pub json: bool,
    pub columns: Vec<String>,
}

/// Result of compiling a query: SQL, named parameters and v1 post-processing.
#[derive(Debug, Clone)]
pub struct CompiledQuery {
    pub sql: String,
    pub params: Vec<(String, rusqlite::types::Value)>,
    pub pipeline: Vec<PipelineStep>,
}

/// A resolved `FROM` target.
struct ResolvedSource {
    source: SqlSource,
    from_sql: String,
    predicate: Option<String>,
    columns: Option<HashSet<String>>,
    numeric: HashSet<String>,
    collection: Option<String>,
}

pub struct V2Compiler<'a> {
    mode: &'a QueryExecMode,
    bag: ParamBag,
    collections: Vec<Collection>,
    params: HashMap<String, Value>,
    cte_defs: HashMap<String, CteDefinition>,
    cte_columns: HashMap<String, Vec<String>>,
    cte_sql: HashMap<String, String>,
    cte_order: Vec<String>,
    rls: HashMap<String, String>,
    visiting: HashSet<String>,
    visited: HashSet<String>,
    has_recursive: bool,
    seq: usize,
    depth: usize,
}

impl<'a> V2Compiler<'a> {
    /// Compile a v2 query for `mode`.
    ///
    /// Errors are prefixed with `FORBIDDEN:` or `BAD_REQUEST:` so the HTTP layer
    /// can map them to 403 / 400 without guessing.
    pub async fn compile(
        db: &dyn Db,
        mode: &'a QueryExecMode,
        query: &V2Query,
    ) -> Result<CompiledQuery, String> {
        let collections = db.list_collections().await.map_err(|e| e.to_string())?;

        let mut compiler = Self {
            mode,
            bag: ParamBag::new(),
            collections,
            params: HashMap::new(),
            cte_defs: HashMap::new(),
            cte_columns: HashMap::new(),
            cte_sql: HashMap::new(),
            cte_order: Vec::new(),
            rls: HashMap::new(),
            visiting: HashSet::new(),
            visited: HashSet::new(),
            has_recursive: false,
            seq: 0,
            depth: 0,
        };

        compiler.resolve_params(query)?;
        compiler.collect_ctes(query)?;
        compiler.plan_cte_order()?;
        compiler.prepare_rls(db, query).await?;
        compiler.compile_ctes()?;

        let block = compiler.compile_block(query, None)?;
        let mut sql = block.sql;

        if !compiler.cte_order.is_empty() {
            let mut parts = Vec::with_capacity(compiler.cte_order.len());
            for name in &compiler.cte_order {
                let body = compiler
                    .cte_sql
                    .get(name)
                    .ok_or_else(|| format!("CTE '{name}' was not compiled"))?
                    .clone();
                parts.push(format!("\"{}\" AS (\n{}\n)", name, body));
            }
            let keyword = if compiler.has_recursive {
                "WITH RECURSIVE"
            } else {
                "WITH"
            };
            sql = format!("{}\n{}\n{}", keyword, parts.join(",\n"), sql);
        }

        Ok(CompiledQuery {
            sql,
            params: compiler.bag.values,
            pipeline: query.pipeline.clone(),
        })
    }

    fn next_alias(&mut self, prefix: &str) -> String {
        self.seq += 1;
        format!("{}{}", prefix, self.seq)
    }

    // ---------------------------------------------------------------------
    // Parameters
    // ---------------------------------------------------------------------

    fn resolve_params(&mut self, q: &V2Query) -> Result<(), String> {
        let now = chrono::Utc::now();
        for (name, raw) in &q.params {
            let resolved = resolve_param_value(raw, now)?;
            self.params.insert(name.clone(), resolved);
        }
        Ok(())
    }

    // ---------------------------------------------------------------------
    // CTE planning
    // ---------------------------------------------------------------------

    fn collect_ctes(&mut self, q: &V2Query) -> Result<(), String> {
        let mut queue: Vec<(String, CteDefinition)> = q
            .queries
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();

        while let Some((name, def)) = queue.pop() {
            if !is_valid_ident(&name) {
                return Err(format!("BAD_REQUEST: invalid CTE name '{name}'"));
            }
            if self.cte_defs.insert(name.clone(), def.clone()).is_some() {
                return Err(format!("BAD_REQUEST: duplicate CTE '{name}'"));
            }
            if self.cte_defs.len() > MAX_CTES {
                return Err(format!("BAD_REQUEST: too many CTEs (max {MAX_CTES})"));
            }
            if matches!(def, CteDefinition::Recursive { .. }) {
                self.has_recursive = true;
            }
            match &def {
                CteDefinition::Recursive { spec } => {
                    queue.extend(
                        spec.base
                            .queries
                            .iter()
                            .map(|(k, v)| (k.clone(), v.clone())),
                    );
                }
                CteDefinition::UnionAll { spec }
                | CteDefinition::Union { spec }
                | CteDefinition::Intersect { spec }
                | CteDefinition::Except { spec } => {
                    for branch in &spec.branches {
                        queue.extend(branch.queries.iter().map(|(k, v)| (k.clone(), v.clone())));
                    }
                }
                CteDefinition::Query(inner) => {
                    queue.extend(inner.queries.iter().map(|(k, v)| (k.clone(), v.clone())));
                }
            }
        }

        Ok(())
    }

    fn plan_cte_order(&mut self) -> Result<(), String> {
        let names: Vec<String> = self.cte_defs.keys().cloned().collect();
        for name in names {
            self.visit_cte(&name)?;
        }
        Ok(())
    }

    fn visit_cte(&mut self, name: &str) -> Result<(), String> {
        if self.visited.contains(name) {
            return Ok(());
        }
        if self.visiting.contains(name) {
            return Err(format!("BAD_REQUEST: cyclic CTE reference at '{name}'"));
        }
        let def = self
            .cte_defs
            .get(name)
            .cloned()
            .ok_or_else(|| format!("BAD_REQUEST: unknown CTE '{name}'"))?;

        self.visiting.insert(name.to_string());
        let mut deps = Vec::new();
        cte_dependencies(&def, name, &mut deps);
        for dep in deps {
            if self.cte_defs.contains_key(&dep) {
                self.visit_cte(&dep)?;
            }
        }
        self.visiting.remove(name);
        self.visited.insert(name.to_string());
        self.cte_order.push(name.to_string());
        Ok(())
    }

    // ---------------------------------------------------------------------
    // Row-level security
    // ---------------------------------------------------------------------

    async fn prepare_rls(&mut self, db: &dyn Db, q: &V2Query) -> Result<(), String> {
        if self.mode.bypass_rls() {
            return Ok(());
        }

        let mut names = Vec::new();
        collect_referenced_collections(q, &mut names, &self.collections);
        names.sort();
        names.dedup();

        for name in names {
            if self.cte_defs.contains_key(&name) || name.starts_with('_') {
                continue;
            }
            let Some(col) = self.collections.iter().find(|c| c.name == name) else {
                continue;
            };
            let policy = col
                .schema
                .as_ref()
                .map(|s| s.policies.read.clone())
                .unwrap_or_else(|| "public".to_string());

            let template = crate::auth::policies::compile_to_sql_aliased(
                &policy,
                self.mode.claims(),
                None,
                Some("{ALIAS}"),
                Some(db),
            )
            .await
            .map_err(|e| format!("policy compilation failed for '{name}': {e}"))?;

            self.rls.insert(name, template);
        }

        Ok(())
    }

    fn rls_predicate(&self, collection: &str, alias: &str) -> Result<Option<String>, String> {
        if self.mode.bypass_rls() {
            return Ok(None);
        }
        Ok(self
            .rls
            .get(collection)
            .map(|template| template.replace("{ALIAS}", alias)))
    }

    fn compile_ctes(&mut self) -> Result<(), String> {
        let order = self.cte_order.clone();
        for name in order {
            let def = self
                .cte_defs
                .get(&name)
                .cloned()
                .ok_or_else(|| format!("BAD_REQUEST: unknown CTE '{name}'"))?;
            let block = self.compile_cte(&name, &def)?;
            self.cte_columns.insert(name.clone(), block.columns.clone());
            self.cte_sql.insert(name, block.sql);
        }
        Ok(())
    }

    // ---------------------------------------------------------------------
    // Sources
    // ---------------------------------------------------------------------

    fn resolve_source(
        &mut self,
        q: &V2Query,
        alias: &str,
        root: bool,
    ) -> Result<ResolvedSource, String> {
        match &q.collection {
            SourceRef::Collection(name) => {
                let is_system = q.system || name.starts_with('_');
                if is_system {
                    if !self.mode.allow_system_tables() {
                        return Err("FORBIDDEN: system tables require an admin token".to_string());
                    }
                    let lowered = name.to_ascii_lowercase();
                    if FORBIDDEN_TABLES.contains(&lowered.as_str()) {
                        return Err(format!("FORBIDDEN: table '{name}' is not queryable"));
                    }
                    if !SYSTEM_TABLES.contains(&lowered.as_str()) {
                        return Err(format!("BAD_REQUEST: unknown system table '{name}'"));
                    }
                    return Ok(ResolvedSource {
                        source: SqlSource::new(alias, false),
                        from_sql: format!("\"{}\" {}", name, alias),
                        predicate: None,
                        columns: None,
                        numeric: HashSet::new(),
                        collection: None,
                    });
                }

                let col = self
                    .collections
                    .iter()
                    .find(|c| &c.name == name)
                    .cloned()
                    .ok_or_else(|| format!("BAD_REQUEST: collection '{name}' not found"))?;

                let mut predicate = format!("{}._collection_id = {}", alias, col.id);
                if let Some(rls) = self.rls_predicate(name, alias)? {
                    if root && rls == "1=0" {
                        return Err(format!("FORBIDDEN: read denied on collection '{name}'"));
                    }
                    predicate.push_str(&format!(" AND ({})", rls));
                }

                Ok(ResolvedSource {
                    source: SqlSource::new(alias, true),
                    from_sql: format!("_records {}", alias),
                    predicate: Some(predicate),
                    columns: None,
                    numeric: numeric_fields(&col.schema),
                    collection: Some(col.name.clone()),
                })
            }
            SourceRef::Ref { name } => {
                let columns = self
                    .cte_columns
                    .get(name)
                    .cloned()
                    .ok_or_else(|| format!("BAD_REQUEST: unknown CTE '{name}'"))?;
                Ok(ResolvedSource {
                    source: SqlSource::new(alias, false),
                    from_sql: format!("\"{}\" {}", name, alias),
                    predicate: None,
                    columns: Some(columns.into_iter().collect()),
                    numeric: HashSet::new(),
                    collection: None,
                })
            }
            SourceRef::Values { rows } => {
                if rows.is_empty() {
                    return Err("BAD_REQUEST: '@values' requires at least one row".to_string());
                }
                let width = rows[0].len();
                if width == 0 {
                    return Err("BAD_REQUEST: '@values' rows must not be empty".to_string());
                }
                let mut tuples = Vec::with_capacity(rows.len());
                for row in rows {
                    if row.len() != width {
                        return Err(
                            "BAD_REQUEST: '@values' rows must all have the same width".to_string()
                        );
                    }
                    let mut cells = Vec::with_capacity(width);
                    for cell in row {
                        cells.push(self.bag.bind_json(cell));
                    }
                    tuples.push(format!("({})", cells.join(", ")));
                }
                let columns: HashSet<String> = (1..=width).map(|i| format!("column{i}")).collect();
                Ok(ResolvedSource {
                    source: SqlSource::new(alias, false),
                    from_sql: format!("(VALUES {}) {}", tuples.join(", "), alias),
                    predicate: None,
                    columns: Some(columns),
                    numeric: HashSet::new(),
                    collection: None,
                })
            }
        }
    }

    // ---------------------------------------------------------------------
    // Field references
    // ---------------------------------------------------------------------

    fn field_sql(
        &self,
        path: &str,
        ctx: &FieldCtx,
        outer: Option<&FieldCtx>,
    ) -> Result<String, String> {
        let _ = outer;
        let mut path = path.trim();
        let mut force_json = false;
        if let Some(rest) = path.strip_prefix("@json:") {
            path = rest;
            force_json = true;
        }
        let path = filter::clean_field(path);
        if path.is_empty() {
            return Err("BAD_REQUEST: empty field reference".to_string());
        }
        validate_path(path)?;

        if !force_json
            && let Some((prefix, rest)) = path.split_once('.')
            && let Some(source) = ctx.expands.get(prefix)
        {
            return Ok(source_field_sql(source, rest));
        }

        Ok(source_field_sql(ctx.source()?, path))
    }

    fn is_numeric(&self, field: &str, ctx: &FieldCtx) -> bool {
        let path = filter::clean_field(field);
        if let Some((prefix, rest)) = path.split_once('.')
            && let Some(set) = ctx.expand_numeric.get(prefix)
        {
            return set.contains(rest);
        }
        ctx.numeric.contains(path)
    }

    /// Field SQL wrapped in `CAST(... AS REAL)` when the field is numeric, so
    /// stringified numbers never compare under SQLite's TEXT > REAL rule.
    fn comparable_field(
        &self,
        field: &str,
        ctx: &FieldCtx,
        outer: Option<&FieldCtx>,
    ) -> Result<String, String> {
        let column = self.field_sql(field, ctx, outer)?;
        if self.is_numeric(field, ctx) {
            Ok(format!("CAST({} AS REAL)", column))
        } else {
            Ok(column)
        }
    }

    // ---------------------------------------------------------------------
    // Expressions
    // ---------------------------------------------------------------------

    fn compile_expr(
        &mut self,
        node: &ExprNode,
        ctx: &FieldCtx,
        outer: Option<&FieldCtx>,
    ) -> Result<String, String> {
        match node {
            ExprNode::Field(path) => self.field_sql(path, ctx, outer),
            ExprNode::Literal(value) => self.compile_value(value, ctx, outer),
            ExprNode::Directive(directive) => {
                let value =
                    serde_json::to_value(directive).map_err(|e| format!("BAD_REQUEST: {e}"))?;
                self.compile_value(&value, ctx, outer)
            }
        }
    }

    fn compile_value(
        &mut self,
        value: &Value,
        ctx: &FieldCtx,
        outer: Option<&FieldCtx>,
    ) -> Result<String, String> {
        match value {
            Value::String(path) => self.field_sql(path, ctx, outer),
            Value::Null => Ok("NULL".to_string()),
            Value::Bool(flag) => {
                Ok(self
                    .bag
                    .bind(rusqlite::types::Value::Integer(if *flag { 1 } else { 0 })))
            }
            Value::Number(_) | Value::Array(_) => Ok(self.bag.bind_json(value)),
            Value::Object(map) => self.compile_object(map, ctx, outer),
        }
    }

    fn compile_object(
        &mut self,
        map: &serde_json::Map<String, Value>,
        ctx: &FieldCtx,
        outer: Option<&FieldCtx>,
    ) -> Result<String, String> {
        if let Some(literal) = map.get("@literal") {
            return Ok(self.bind_literal(literal));
        }
        if let Some(param) = map.get("@param").and_then(|p| p.as_str()) {
            let resolved = self
                .params
                .get(param)
                .cloned()
                .ok_or_else(|| format!("BAD_REQUEST: unknown param '{param}'"))?;
            return Ok(self.bind_literal(&resolved));
        }
        if let Some(path) = map.get("@col").and_then(|p| p.as_str()) {
            return self.field_sql(path, ctx, outer);
        }
        if let Some(spec) = map.get("@fn") {
            let spec: FnSpec =
                serde_json::from_value(spec.clone()).map_err(|e| format!("BAD_REQUEST: {e}"))?;
            return self.compile_fn(&spec, ctx, outer);
        }
        if let Some(spec) = map.get("@case") {
            let spec: CaseSpec =
                serde_json::from_value(spec.clone()).map_err(|e| format!("BAD_REQUEST: {e}"))?;
            return self.compile_case(&spec, ctx, outer);
        }
        if let Some(spec) = map.get("@cast") {
            let spec: CastSpec =
                serde_json::from_value(spec.clone()).map_err(|e| format!("BAD_REQUEST: {e}"))?;
            return self.compile_cast(&spec, ctx, outer);
        }
        if let Some(spec) = map.get("@scalar") {
            let spec: ScalarSpec =
                serde_json::from_value(spec.clone()).map_err(|e| format!("BAD_REQUEST: {e}"))?;
            return self.compile_scalar(&spec, ctx, outer);
        }
        if let Some(spec) = map.get("@get") {
            let spec: ScalarSpec =
                serde_json::from_value(spec.clone()).map_err(|e| format!("BAD_REQUEST: {e}"))?;
            return self.compile_scalar(&spec, ctx, outer);
        }
        if let Some(spec) = map.get("@exists") {
            let spec: ExistsSpec =
                serde_json::from_value(spec.clone()).map_err(|e| format!("BAD_REQUEST: {e}"))?;
            return self.compile_exists(&spec, ctx, outer);
        }
        if let Some(spec) = map.get("@raw") {
            let spec: RawSpec =
                serde_json::from_value(spec.clone()).map_err(|e| format!("BAD_REQUEST: {e}"))?;
            return self.compile_raw(&spec);
        }
        if let Some(reference) = map.get("@ref").and_then(|r| r.as_str()) {
            return self.field_sql(reference, ctx, outer);
        }
        if let Some(reference) = map.get("$ref").and_then(|r| r.as_str()) {
            // Inside a subquery `$ref` points at the enclosing row.
            return match outer {
                Some(outer_ctx) => self.field_sql(reference, outer_ctx, None),
                None => self.field_sql(reference, ctx, None),
            };
        }
        if let Some(spec) = map.get("$get") {
            let spec: ScalarSpec =
                serde_json::from_value(spec.clone()).map_err(|e| format!("BAD_REQUEST: {e}"))?;
            return self.compile_scalar(&spec, ctx, outer);
        }
        if let Some(expr) = map.get("$expr") {
            return self.compile_bool_expr(expr, ctx, outer);
        }
        if let Some((op, args)) = map.iter().next()
            && op.starts_with('$')
        {
            return self.compile_operator(op, args, ctx, outer);
        }

        // Anything else is a literal JSON value.
        Ok(self.bag.bind_json(&Value::Object(map.clone())))
    }

    fn bind_literal(&mut self, value: &Value) -> String {
        match value {
            Value::String(text) => self.bag.bind(rusqlite::types::Value::Text(text.clone())),
            Value::Number(number) => {
                if let Some(int) = number.as_i64() {
                    self.bag.bind(rusqlite::types::Value::Integer(int))
                } else {
                    self.bag
                        .bind(rusqlite::types::Value::Real(number.as_f64().unwrap_or(0.0)))
                }
            }
            Value::Bool(flag) => {
                self.bag
                    .bind(rusqlite::types::Value::Integer(if *flag { 1 } else { 0 }))
            }
            Value::Null => self.bag.bind(rusqlite::types::Value::Null),
            other => self.bag.bind_json(other),
        }
    }

    fn compile_case(
        &mut self,
        spec: &CaseSpec,
        ctx: &FieldCtx,
        outer: Option<&FieldCtx>,
    ) -> Result<String, String> {
        if spec.cases.is_empty() {
            return Err("BAD_REQUEST: '@case' requires at least one branch".to_string());
        }
        let mut sql = String::from("CASE");
        for branch in &spec.cases {
            let when = self.compile_filter(&branch.when, ctx, outer)?;
            let when =
                when.ok_or_else(|| "BAD_REQUEST: '@case' branch has an empty filter".to_string())?;
            // Bare strings inside a CASE branch are literals, not column names.
            let then = self.compile_branch_value(&branch.then, ctx, outer)?;
            sql.push_str(&format!(" WHEN {} THEN {}", when, then));
        }
        if let Some(otherwise) = &spec.else_expr {
            let value = self.compile_branch_value(otherwise, ctx, outer)?;
            sql.push_str(&format!(" ELSE {}", value));
        }
        sql.push_str(" END");
        Ok(sql)
    }

    fn compile_branch_value(
        &mut self,
        value: &Value,
        ctx: &FieldCtx,
        outer: Option<&FieldCtx>,
    ) -> Result<String, String> {
        match value {
            Value::String(text) => Ok(self.bind_literal(&Value::String(text.clone()))),
            other => self.compile_value(other, ctx, outer),
        }
    }

    fn compile_cast(
        &mut self,
        spec: &CastSpec,
        ctx: &FieldCtx,
        outer: Option<&FieldCtx>,
    ) -> Result<String, String> {
        let target = match spec.to.to_ascii_lowercase().as_str() {
            "integer" | "int" | "bigint" => "INTEGER",
            "real" | "float" | "double" => "REAL",
            "text" | "string" => "TEXT",
            "blob" => "BLOB",
            "numeric" | "decimal" => "NUMERIC",
            other => return Err(format!("BAD_REQUEST: unsupported cast target '{other}'")),
        };
        let value = self.compile_value(&spec.value, ctx, outer)?;
        Ok(format!("CAST({} AS {})", value, target))
    }

    fn compile_raw(&mut self, spec: &RawSpec) -> Result<String, String> {
        if !self.mode.allow_raw() {
            return Err(
                "FORBIDDEN: @raw is only permitted inside server-side QuickJS scripts".to_string(),
            );
        }
        if spec.sql.contains(';') {
            return Err("BAD_REQUEST: @raw must be a single statement".to_string());
        }
        let mut sql = spec.sql.clone();
        for param in &spec.params {
            if !sql.contains('?') {
                return Err("BAD_REQUEST: @raw has fewer placeholders than params".to_string());
            }
            let name = self.bag.bind_json(param);
            sql = sql.replacen('?', &name, 1);
        }
        if sql.contains('?') {
            return Err("BAD_REQUEST: @raw has more placeholders than params".to_string());
        }
        Ok(format!("({})", sql))
    }

    fn compile_fn(
        &mut self,
        spec: &FnSpec,
        ctx: &FieldCtx,
        outer: Option<&FieldCtx>,
    ) -> Result<String, String> {
        let name = spec.name.to_ascii_lowercase();
        let mut args = Vec::with_capacity(spec.args.len());
        for arg in &spec.args {
            args.push(self.compile_value(arg, ctx, outer)?);
        }

        match name.as_str() {
            "add" => binary_op("+", &args, &name),
            "sub" => binary_op("-", &args, &name),
            "mul" => binary_op("*", &args, &name),
            "mod" => binary_op("%", &args, &name),
            "div" => {
                let (a, b) = two_args(&args, &name)?;
                Ok(format!(
                    "CASE WHEN {b} IS NULL OR {b} = 0 THEN NULL ELSE {a} / {b} END"
                ))
            }
            "round" => match args.len() {
                1 => Ok(format!("ROUND({})", args[0])),
                2 => Ok(format!("ROUND({}, {})", args[0], args[1])),
                _ => Err("BAD_REQUEST: 'round' expects 1 or 2 arguments".to_string()),
            },
            "abs" => unary_op("ABS", &args, &name),
            "lower" => unary_op("LOWER", &args, &name),
            "upper" => unary_op("UPPER", &args, &name),
            "trim" => unary_op("TRIM", &args, &name),
            "length" => unary_op("LENGTH", &args, &name),
            "coalesce" => {
                if args.is_empty() {
                    return Err("BAD_REQUEST: 'coalesce' expects at least one argument".to_string());
                }
                Ok(format!("COALESCE({})", args.join(", ")))
            }
            "nullif" => {
                let (a, b) = two_args(&args, &name)?;
                Ok(format!("NULLIF({}, {})", a, b))
            }
            "substr" => {
                if args.len() < 2 {
                    return Err("BAD_REQUEST: 'substr' expects (text, start[, length])".to_string());
                }
                Ok(format!("SUBSTR({})", args.join(", ")))
            }
            "strftime" => {
                let format = spec.args.first().and_then(|a| a.as_str()).ok_or_else(|| {
                    "BAD_REQUEST: 'strftime' expects a literal format".to_string()
                })?;
                let value = args
                    .get(1)
                    .ok_or_else(|| "BAD_REQUEST: 'strftime' expects (format, value)".to_string())?;
                Ok(format!(
                    "strftime('{}', {})",
                    format.replace('\'', "''"),
                    value
                ))
            }
            "date_trunc" => {
                let unit = spec.args.first().and_then(|a| a.as_str()).ok_or_else(|| {
                    "BAD_REQUEST: 'date_trunc' expects a literal unit".to_string()
                })?;
                let value = args
                    .get(1)
                    .ok_or_else(|| "BAD_REQUEST: 'date_trunc' expects (unit, value)".to_string())?;
                let pattern = match unit.to_ascii_lowercase().as_str() {
                    "year" => "%Y-01-01",
                    "month" => "%Y-%m-01",
                    "week" => "%Y-%m-%d",
                    "day" => "%Y-%m-%d",
                    "hour" => "%Y-%m-%d %H:00:00",
                    other => {
                        return Err(format!("BAD_REQUEST: unknown date_trunc unit '{other}'"));
                    }
                };
                Ok(format!("strftime('{}', {})", pattern, value))
            }
            "count" => {
                if let Some(single) = spec.args.first()
                    && let Some(get) = single.get("@get")
                {
                    return self.compile_count_subquery(get, ctx, outer);
                }
                Ok(format!(
                    "COUNT({})",
                    args.first().cloned().unwrap_or_else(|| "*".to_string())
                ))
            }
            other => Err(format!("BAD_REQUEST: unsupported function '{other}'")),
        }
    }

    fn compile_operator(
        &mut self,
        op: &str,
        args: &Value,
        ctx: &FieldCtx,
        outer: Option<&FieldCtx>,
    ) -> Result<String, String> {
        let list: Vec<Value> = match args {
            Value::Array(items) => items.clone(),
            other => vec![other.clone()],
        };
        let mut parts = Vec::with_capacity(list.len());
        for item in &list {
            parts.push(self.compile_value(item, ctx, outer)?);
        }

        match op {
            "$and" | "$or" => {
                if parts.is_empty() {
                    return Ok("1=1".to_string());
                }
                let joiner = if op == "$and" { " AND " } else { " OR " };
                Ok(format!("({})", parts.join(joiner)))
            }
            "$not" => {
                let inner = parts
                    .first()
                    .ok_or_else(|| "BAD_REQUEST: '$not' expects one argument".to_string())?;
                Ok(format!("NOT ({})", inner))
            }
            "$lt" | "$lte" | "$gt" | "$gte" | "$eq" | "$neq" | "$ne" => {
                let (a, b) = two_args(&parts, op)?;
                let sql_op = match op {
                    "$lt" => "<",
                    "$lte" => "<=",
                    "$gt" => ">",
                    "$gte" => ">=",
                    "$eq" => "=",
                    _ => "<>",
                };
                Ok(format!("({} {} {})", a, sql_op, b))
            }
            "$isNull" => {
                let a = parts
                    .first()
                    .ok_or_else(|| "BAD_REQUEST: '$isNull' expects one argument".to_string())?;
                Ok(format!("({} IS NULL)", a))
            }
            "$notNull" => {
                let a = parts
                    .first()
                    .ok_or_else(|| "BAD_REQUEST: '$notNull' expects one argument".to_string())?;
                Ok(format!("({} IS NOT NULL)", a))
            }
            "$add" => binary_op("+", &parts, op),
            "$sub" => binary_op("-", &parts, op),
            "$mul" => binary_op("*", &parts, op),
            "$div" => {
                let (a, b) = two_args(&parts, op)?;
                Ok(format!(
                    "CASE WHEN {b} IS NULL OR {b} = 0 THEN NULL ELSE {a} / {b} END"
                ))
            }
            "$mod" => binary_op("%", &parts, op),
            other => Err(format!(
                "BAD_REQUEST: unsupported expression operator '{other}'"
            )),
        }
    }

    fn compile_bool_expr(
        &mut self,
        value: &Value,
        ctx: &FieldCtx,
        outer: Option<&FieldCtx>,
    ) -> Result<String, String> {
        let Value::Object(map) = value else {
            return Err("BAD_REQUEST: '$expr' expects an operator object".to_string());
        };
        let Some((op, args)) = map.iter().next() else {
            return Err("BAD_REQUEST: '$expr' cannot be empty".to_string());
        };
        self.compile_operator(op, args, ctx, outer)
    }

    // ---------------------------------------------------------------------
    // Subqueries
    // ---------------------------------------------------------------------

    fn subquery_source(
        &mut self,
        collection: &str,
        filter: &Option<Value>,
        outer_ctx: &FieldCtx,
    ) -> Result<(String, FieldCtx, String), String> {
        let alias = self.next_alias("s");

        let (from_sql, source, predicate, columns, numeric, name) =
            if let Some(columns) = self.cte_columns.get(collection).cloned() {
                (
                    format!("\"{}\" {}", collection, alias),
                    SqlSource::new(alias.clone(), false),
                    None,
                    Some(columns.into_iter().collect::<HashSet<String>>()),
                    HashSet::new(),
                    None,
                )
            } else {
                let col = self
                    .collections
                    .iter()
                    .find(|c| c.name == collection)
                    .cloned()
                    .ok_or_else(|| format!("BAD_REQUEST: collection '{collection}' not found"))?;
                let mut predicate = format!("{}._collection_id = {}", alias, col.id);
                if let Some(rls) = self.rls_predicate(collection, &alias)? {
                    predicate.push_str(&format!(" AND ({})", rls));
                }
                (
                    format!("_records {}", alias),
                    SqlSource::new(alias.clone(), true),
                    Some(predicate),
                    None,
                    numeric_fields(&col.schema),
                    Some(col.name.clone()),
                )
            };

        let mut ctx = FieldCtx::new(source);
        ctx.columns = columns;
        ctx.numeric = numeric;
        ctx.collection = name;

        let mut parts = Vec::new();
        if let Some(predicate) = predicate {
            parts.push(predicate);
        }
        if let Some(filter) = filter
            && let Some(sql) = self.compile_filter(filter, &ctx, Some(outer_ctx))?
        {
            parts.push(sql);
        }

        let where_sql = if parts.is_empty() {
            "1=1".to_string()
        } else {
            parts.join(" AND ")
        };

        Ok((from_sql, ctx, where_sql))
    }

    fn compile_scalar(
        &mut self,
        spec: &ScalarSpec,
        ctx: &FieldCtx,
        outer: Option<&FieldCtx>,
    ) -> Result<String, String> {
        let (from_sql, sub_ctx, where_sql) =
            self.subquery_source(&spec.collection, &spec.filter, ctx)?;
        let field = spec.field.clone().unwrap_or_else(|| "id".to_string());
        let field_sql = self.field_sql(&field, &sub_ctx, None)?;

        let mut sql = format!(
            "(SELECT {} FROM {} WHERE {}",
            field_sql, from_sql, where_sql
        );
        if let Some(order) = &spec.order_by {
            let order_sql = self.compile_order_by(order, &sub_ctx)?;
            sql.push_str(&format!(" ORDER BY {}", order_sql));
        }
        let limit = spec.limit.unwrap_or(1).max(1);
        sql.push_str(&format!(" LIMIT {}))", limit));
        let _ = outer;
        Ok(sql)
    }

    fn compile_exists(
        &mut self,
        spec: &ExistsSpec,
        ctx: &FieldCtx,
        outer: Option<&FieldCtx>,
    ) -> Result<String, String> {
        let (from_sql, _sub_ctx, where_sql) =
            self.subquery_source(&spec.collection, &spec.filter, ctx)?;
        let _ = outer;
        Ok(format!(
            "EXISTS (SELECT 1 FROM {} WHERE {})",
            from_sql, where_sql
        ))
    }

    /// `SELECT <field> AS "<name>" FROM ...` used by `$in` / `$nin` against a
    /// `@get()` payload.
    fn compile_get_subquery(
        &mut self,
        spec: &Value,
        ctx: &FieldCtx,
        outer: Option<&FieldCtx>,
    ) -> Result<(String, String), String> {
        let parsed: ScalarSpec =
            serde_json::from_value(spec.clone()).map_err(|e| format!("BAD_REQUEST: {e}"))?;
        let (from_sql, sub_ctx, where_sql) =
            self.subquery_source(&parsed.collection, &parsed.filter, ctx)?;
        let field = parsed.field.clone().unwrap_or_else(|| "id".to_string());
        let field_sql = self.field_sql(&field, &sub_ctx, None)?;
        let name = field.rsplit('.').next().unwrap_or("value").to_string();

        let mut sql = format!(
            "SELECT {} AS \"{}\" FROM {} WHERE {}",
            field_sql, name, from_sql, where_sql
        );
        if let Some(order) = &parsed.order_by {
            let order_sql = self.compile_order_by(order, &sub_ctx)?;
            sql.push_str(&format!(" ORDER BY {}", order_sql));
        }
        if let Some(limit) = parsed.limit {
            sql.push_str(&format!(" LIMIT {}", limit));
        }
        let _ = outer;
        Ok((sql, name))
    }

    fn compile_count_subquery(
        &mut self,
        spec: &Value,
        ctx: &FieldCtx,
        outer: Option<&FieldCtx>,
    ) -> Result<String, String> {
        let parsed: ScalarSpec =
            serde_json::from_value(spec.clone()).map_err(|e| format!("BAD_REQUEST: {e}"))?;
        let (from_sql, _sub_ctx, where_sql) =
            self.subquery_source(&parsed.collection, &parsed.filter, ctx)?;
        let _ = outer;
        Ok(format!(
            "(SELECT COUNT(*) FROM {} WHERE {})",
            from_sql, where_sql
        ))
    }
}

// -------------------------------------------------------------------------
// Free helpers
// -------------------------------------------------------------------------

fn binary_op(op: &str, args: &[String], name: &str) -> Result<String, String> {
    let (a, b) = two_args(args, name)?;
    Ok(format!("({} {} {})", a, op, b))
}

fn unary_op(func: &str, args: &[String], name: &str) -> Result<String, String> {
    let value = args
        .first()
        .ok_or_else(|| format!("BAD_REQUEST: '{name}' expects one argument"))?;
    Ok(format!("{}({})", func, value))
}

fn two_args<'a>(args: &'a [String], name: &str) -> Result<(&'a String, &'a String), String> {
    if args.len() != 2 {
        return Err(format!("BAD_REQUEST: '{name}' expects two arguments"));
    }
    Ok((&args[0], &args[1]))
}

/// Identifier check from the spec: `^[a-zA-Z_][a-zA-Z0-9_]*$`.
pub fn is_valid_ident(value: &str) -> bool {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn validate_path(path: &str) -> Result<(), String> {
    for part in path.split('.') {
        if !is_valid_ident(part) {
            return Err(format!("BAD_REQUEST: invalid identifier in '{path}'"));
        }
    }
    Ok(())
}

fn quote_ident(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

fn source_field_sql(source: &SqlSource, path: &str) -> String {
    if source.json {
        filter::column_sql(&source.alias, path)
    } else {
        let last = path.rsplit('.').next().unwrap_or(path);
        format!("{}.{}", source.alias, quote_ident(last))
    }
}

fn numeric_fields(schema: &Option<CollectionSchema>) -> HashSet<String> {
    let mut out = HashSet::new();
    if let Some(schema) = schema {
        for (name, definition) in &schema.fields {
            if matches!(
                definition.r#type,
                FieldType::Number | FieldType::Relation | FieldType::Owner
            ) {
                out.insert(name.clone());
            }
        }
    }
    out
}

fn resolve_param_value(raw: &Value, now: chrono::DateTime<chrono::Utc>) -> Result<Value, String> {
    let Some(map) = raw.as_object() else {
        return Ok(raw.clone());
    };

    if map.get("@now").is_some_and(|v| v.as_bool().unwrap_or(true)) {
        return Ok(Value::String(now.to_rfc3339()));
    }

    if let Some(interval) = map.get("@interval") {
        let unit = interval
            .get("unit")
            .and_then(|u| u.as_str())
            .ok_or_else(|| "BAD_REQUEST: '@interval' requires a unit".to_string())?;
        let amount = interval
            .get("amount")
            .and_then(|a| a.as_i64())
            .ok_or_else(|| "BAD_REQUEST: '@interval' requires an amount".to_string())?;
        let anchor = match interval.get("anchor") {
            Some(anchor) => resolve_param_value(anchor, now)?,
            None => Value::String(now.to_rfc3339()),
        };
        let anchor = anchor.as_str().ok_or_else(|| {
            "BAD_REQUEST: '@interval' anchor must resolve to a timestamp".to_string()
        })?;
        let base = chrono::DateTime::parse_from_rfc3339(anchor)
            .map(|d| d.with_timezone(&chrono::Utc))
            .unwrap_or(now);
        return Ok(Value::String(
            shift_datetime(base, unit, amount)?.to_rfc3339(),
        ));
    }

    Ok(raw.clone())
}

fn shift_datetime(
    base: chrono::DateTime<chrono::Utc>,
    unit: &str,
    amount: i64,
) -> Result<chrono::DateTime<chrono::Utc>, String> {
    let months = |n: i64| chrono::Months::new(n.unsigned_abs() as u32);
    let seconds = |n: i64| chrono::Duration::seconds(n.unsigned_abs() as i64);

    let shifted = match unit {
        "year" if amount >= 0 => base.checked_add_months(months(amount * 12)),
        "year" => base.checked_sub_months(months(amount * 12)),
        "month" if amount >= 0 => base.checked_add_months(months(amount)),
        "month" => base.checked_sub_months(months(amount)),
        "week" if amount >= 0 => base.checked_add_signed(seconds(amount * 604_800)),
        "week" => base.checked_sub_signed(seconds(amount * 604_800)),
        "day" if amount >= 0 => base.checked_add_signed(seconds(amount * 86_400)),
        "day" => base.checked_sub_signed(seconds(amount * 86_400)),
        "hour" if amount >= 0 => base.checked_add_signed(seconds(amount * 3_600)),
        "hour" => base.checked_sub_signed(seconds(amount * 3_600)),
        "minute" if amount >= 0 => base.checked_add_signed(seconds(amount * 60)),
        "minute" => base.checked_sub_signed(seconds(amount * 60)),
        "second" if amount >= 0 => base.checked_add_signed(seconds(amount)),
        "second" => base.checked_sub_signed(seconds(amount)),
        other => return Err(format!("BAD_REQUEST: unknown interval unit '{other}'")),
    };

    shifted.ok_or_else(|| "BAD_REQUEST: interval is out of range".to_string())
}

/// Names a CTE definition depends on, ignoring its own recursive self-reference.
fn cte_dependencies(def: &CteDefinition, self_name: &str, out: &mut Vec<String>) {
    match def {
        CteDefinition::Recursive { spec } => {
            query_references(&spec.base, out);
            let mut step_refs = Vec::new();
            if let Some(filter) = &spec.step.filter {
                value_references(filter, &mut step_refs);
            }
            value_references(
                &serde_json::to_value(&spec.step.select).unwrap_or(Value::Null),
                &mut step_refs,
            );
            for name in step_refs {
                if name != self_name && name != spec.step.join.collection {
                    out.push(name);
                }
            }
        }
        CteDefinition::UnionAll { spec }
        | CteDefinition::Union { spec }
        | CteDefinition::Intersect { spec }
        | CteDefinition::Except { spec } => {
            for branch in &spec.branches {
                query_references(branch, out);
            }
        }
        CteDefinition::Query(inner) => query_references(inner, out),
    }
}

/// Collection / CTE names referenced by a query block.
fn query_references(q: &V2Query, out: &mut Vec<String>) {
    if let Some(name) = q.collection.referenced_cte() {
        out.push(name.to_string());
    }
    if let Some(filter) = &q.filter {
        value_references(filter, out);
    }
    if let Some(having) = &q.having {
        value_references(having, out);
    }
    value_references(&serde_json::to_value(&q.select).unwrap_or(Value::Null), out);
    value_references(
        &serde_json::to_value(&q.aggregate).unwrap_or(Value::Null),
        out,
    );
    value_references(&serde_json::to_value(&q.window).unwrap_or(Value::Null), out);
    value_references(
        &serde_json::to_value(&q.group_by).unwrap_or(Value::Null),
        out,
    );
    for (_, spec) in &q.expand {
        match spec {
            ExpandSpec::Lateral { query } => query_references(query, out),
            ExpandSpec::Relation(rel) => {
                if let Some(filter) = &rel.filter {
                    value_references(filter, out);
                }
            }
        }
    }
    for (_, def) in &q.queries {
        cte_dependencies(def, "", out);
    }
}

/// Walks any JSON value collecting `@ref`, `@scalar`, `@exists` and `@get`
/// collection names.
fn value_references(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            if let Some(reference) = map.get("@ref").and_then(|r| r.as_str()) {
                out.push(reference.to_string());
            }
            for key in ["@scalar", "@exists", "@get", "$get"] {
                if let Some(spec) = map.get(key)
                    && let Some(name) = spec.get("collection").and_then(|c| c.as_str())
                {
                    out.push(name.to_string());
                }
            }
            for (_, inner) in map {
                value_references(inner, out);
            }
        }
        Value::Array(items) => {
            for item in items {
                value_references(item, out);
            }
        }
        _ => {}
    }
}

/// Every collection a query reads, including relation expand targets.
fn collect_referenced_collections(q: &V2Query, out: &mut Vec<String>, collections: &[Collection]) {
    if let Some(name) = q.collection.collection_name() {
        out.push(name.to_string());
    }
    let mut referenced = Vec::new();
    query_references(q, &mut referenced);
    for name in referenced {
        out.push(name);
    }

    // Relation expands read the target collection even when it is never named
    // in an expression.
    if let Some(base_name) = q.collection.collection_name()
        && let Some(base) = collections.iter().find(|c| c.name == base_name)
        && let Some(schema) = &base.schema
    {
        for (name, spec) in &q.expand {
            if matches!(spec, ExpandSpec::Relation(_))
                && let Some(rel) = schema.relations.get(name)
            {
                out.push(rel.target_collection.clone());
            }
        }
    }

    for (_, spec) in &q.expand {
        if let ExpandSpec::Lateral { query } = spec {
            collect_referenced_collections(query, out, collections);
        }
    }
    for (_, def) in &q.queries {
        match def {
            CteDefinition::Recursive { spec } => {
                collect_referenced_collections(&spec.base, out, collections);
                out.push(spec.step.collection.clone());
            }
            CteDefinition::UnionAll { spec }
            | CteDefinition::Union { spec }
            | CteDefinition::Intersect { spec }
            | CteDefinition::Except { spec } => {
                for branch in &spec.branches {
                    collect_referenced_collections(branch, out, collections);
                }
            }
            CteDefinition::Query(inner) => collect_referenced_collections(inner, out, collections),
        }
    }
}

impl<'a> V2Compiler<'a> {
    // ---------------------------------------------------------------------
    // Filters
    // ---------------------------------------------------------------------

    fn compile_filter(
        &mut self,
        json: &Value,
        ctx: &FieldCtx,
        outer: Option<&FieldCtx>,
    ) -> Result<Option<String>, String> {
        let node = FilterNode::try_parse(json).map_err(|e| format!("BAD_REQUEST: {e}"))?;
        self.compile_node(&node, ctx, outer)
    }

    fn compile_node(
        &mut self,
        node: &FilterNode,
        ctx: &FieldCtx,
        outer: Option<&FieldCtx>,
    ) -> Result<Option<String>, String> {
        match node {
            FilterNode::Empty => Ok(None),
            FilterNode::Never => Ok(Some("1=0".to_string())),
            FilterNode::Group { op, children } => {
                let mut parts = Vec::with_capacity(children.len());
                for child in children {
                    if let Some(sql) = self.compile_node(child, ctx, outer)? {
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
            FilterNode::Condition { field, op, value } => self
                .compile_condition(field, op, value, ctx, outer)
                .map(Some),
        }
    }

    fn compile_condition(
        &mut self,
        field: &str,
        op: &FilterOp,
        value: &Value,
        ctx: &FieldCtx,
        outer: Option<&FieldCtx>,
    ) -> Result<String, String> {
        match op {
            FilterOp::Expr => self.compile_bool_expr(value, ctx, outer),
            FilterOp::IsNull => Ok(format!("{} IS NULL", self.field_sql(field, ctx, outer)?)),
            FilterOp::NotNull => Ok(format!(
                "{} IS NOT NULL",
                self.field_sql(field, ctx, outer)?
            )),
            FilterOp::Between => {
                let bounds = value
                    .as_array()
                    .ok_or_else(|| "BAD_REQUEST: '$between' expects two bounds".to_string())?;
                if bounds.len() != 2 {
                    return Err("BAD_REQUEST: '$between' expects exactly two bounds".to_string());
                }
                let column = self.comparable_field(field, ctx, outer)?;
                let low = self.compile_value(&bounds[0], ctx, outer)?;
                let high = self.compile_value(&bounds[1], ctx, outer)?;
                Ok(format!("({} BETWEEN {} AND {})", column, low, high))
            }
            FilterOp::AnyIn | FilterOp::AllIn | FilterOp::NoneIn => {
                self.compile_set_condition(field, op, value, ctx, outer)
            }
            FilterOp::InRef | FilterOp::NinRef => {
                self.compile_ref_condition(field, op, value, ctx, outer)
            }
            FilterOp::In | FilterOp::Nin => {
                self.compile_literal_membership(field, op, value, ctx, outer)
            }
            FilterOp::Eq | FilterOp::Neq => {
                let column = self.field_sql(field, ctx, outer)?;
                let bound = self.compile_value(value, ctx, outer)?;
                let membership = format!(
                    "({column} IN ({bound}) OR CAST({column} AS TEXT) IN (CAST({bound} AS TEXT)) OR CAST({column} AS INTEGER) IN (CAST({bound} AS INTEGER)))"
                );
                Ok(if matches!(op, FilterOp::Neq) {
                    format!("NOT {}", membership)
                } else {
                    membership
                })
            }
            FilterOp::Gt | FilterOp::Gte | FilterOp::Lt | FilterOp::Lte => {
                let column = self.comparable_field(field, ctx, outer)?;
                let bound = self.compile_value(value, ctx, outer)?;
                let sql_op = match op {
                    FilterOp::Gt => ">",
                    FilterOp::Gte => ">=",
                    FilterOp::Lt => "<",
                    _ => "<=",
                };
                Ok(format!("{} {} {}", column, sql_op, bound))
            }
            FilterOp::Like => {
                let column = self.field_sql(field, ctx, outer)?;
                let bound = self.compile_value(value, ctx, outer)?;
                Ok(format!("{} LIKE {}", column, bound))
            }
            FilterOp::Contains => {
                let column = self.field_sql(field, ctx, outer)?;
                let pattern = match value {
                    Value::String(text) => Value::String(format!("%{}%", text)),
                    other => other.clone(),
                };
                let bound = self.bag.bind_json(&pattern);
                Ok(format!("{} LIKE {}", column, bound))
            }
        }
    }

    fn compile_set_condition(
        &mut self,
        field: &str,
        op: &FilterOp,
        value: &Value,
        ctx: &FieldCtx,
        outer: Option<&FieldCtx>,
    ) -> Result<String, String> {
        let source = ctx.source()?.clone();
        if !source.json {
            return Err("BAD_REQUEST: array operators require a collection source".to_string());
        }
        let path = filter::clean_field(field).to_string();
        validate_path(&path)?;

        let items = self.resolve_array(value)?;
        if items.is_empty() {
            return Ok(if matches!(op, FilterOp::AnyIn) {
                "1=0".to_string()
            } else {
                "1=1".to_string()
            });
        }

        let mut bounds = Vec::with_capacity(items.len());
        for item in &items {
            bounds.push(self.compile_value(item, ctx, outer)?);
        }
        let list = bounds.join(", ");

        let mut deduped: Vec<String> = items.iter().map(|v| v.to_string()).collect();
        deduped.sort();
        deduped.dedup();
        let count = deduped.len();

        let alias = &source.alias;
        Ok(match op {
            FilterOp::AnyIn => format!(
                "(json_type({alias}._data, '$.{path}') = 'array' AND EXISTS (SELECT 1 FROM json_each({alias}._data, '$.{path}') WHERE value IN ({list})))"
            ),
            FilterOp::AllIn => format!(
                "(json_type({alias}._data, '$.{path}') = 'array' AND (SELECT COUNT(DISTINCT value) FROM json_each({alias}._data, '$.{path}') WHERE value IN ({list})) = {count})"
            ),
            _ => format!(
                "(json_type({alias}._data, '$.{path}') IS NULL OR json_type({alias}._data, '$.{path}') != 'array' OR NOT EXISTS (SELECT 1 FROM json_each({alias}._data, '$.{path}') WHERE value IN ({list})))"
            ),
        })
    }

    fn compile_literal_membership(
        &mut self,
        field: &str,
        op: &FilterOp,
        value: &Value,
        ctx: &FieldCtx,
        outer: Option<&FieldCtx>,
    ) -> Result<String, String> {
        let items = self.resolve_array(value)?;
        if items.is_empty() {
            return Ok(if matches!(op, FilterOp::Nin) {
                "1=1".to_string()
            } else {
                "1=0".to_string()
            });
        }

        let column = self.field_sql(field, ctx, outer)?;
        let mut clauses = Vec::with_capacity(items.len());
        for item in &items {
            let bound = self.compile_value(item, ctx, outer)?;
            clauses.push(format!(
                "({column} IN ({bound}) OR CAST({column} AS TEXT) IN (CAST({bound} AS TEXT)) OR CAST({column} AS INTEGER) IN (CAST({bound} AS INTEGER)))"
            ));
        }

        Ok(if matches!(op, FilterOp::Nin) {
            format!("NOT ({})", clauses.join(" OR "))
        } else {
            format!("({})", clauses.join(" OR "))
        })
    }

    fn compile_ref_condition(
        &mut self,
        field: &str,
        op: &FilterOp,
        value: &Value,
        ctx: &FieldCtx,
        outer: Option<&FieldCtx>,
    ) -> Result<String, String> {
        let column = self.field_sql(field, ctx, outer)?;
        let map = value
            .as_object()
            .ok_or_else(|| "BAD_REQUEST: expected '@ref' or '@get'".to_string())?;

        if let Some(reference) = map.get("@ref") {
            let name = reference
                .as_str()
                .ok_or_else(|| "BAD_REQUEST: '@ref' expects a CTE name".to_string())?;
            let columns = self
                .cte_columns
                .get(name)
                .cloned()
                .ok_or_else(|| format!("BAD_REQUEST: unknown CTE '{name}'"))?;
            let first = columns
                .first()
                .cloned()
                .ok_or_else(|| format!("BAD_REQUEST: CTE '{name}' projects no columns"))?;
            return Ok(match op {
                // NOT IN would turn a single NULL into "match nothing", so the
                // negative form is always expressed as NOT EXISTS.
                FilterOp::NinRef => format!(
                    "NOT EXISTS (SELECT 1 FROM \"{}\" _n WHERE _n.{} = {})",
                    name,
                    quote_ident(&first),
                    column
                ),
                _ => format!(
                    "{} IN (SELECT {} FROM \"{}\")",
                    column,
                    quote_ident(&first),
                    name
                ),
            });
        }

        if let Some(spec) = map.get("@get") {
            let (select_sql, name) = self.compile_get_subquery(spec, ctx, outer)?;
            return Ok(match op {
                FilterOp::NinRef => format!(
                    "NOT EXISTS (SELECT 1 FROM ({}) _n WHERE _n.{} = {})",
                    select_sql,
                    quote_ident(&name),
                    column
                ),
                _ => format!("{} IN ({})", column, select_sql),
            });
        }

        Err("BAD_REQUEST: expected '@ref' or '@get'".to_string())
    }

    fn resolve_array(&self, value: &Value) -> Result<Vec<Value>, String> {
        match value {
            Value::Array(items) => Ok(items.clone()),
            Value::Object(map) => {
                let name = map
                    .get("@param")
                    .and_then(|p| p.as_str())
                    .ok_or_else(|| "BAD_REQUEST: expected an array or '@param'".to_string())?;
                let resolved = self
                    .params
                    .get(name)
                    .ok_or_else(|| format!("BAD_REQUEST: unknown param '{name}'"))?;
                resolved
                    .as_array()
                    .cloned()
                    .ok_or_else(|| format!("BAD_REQUEST: param '{name}' is not an array"))
            }
            _ => Err("BAD_REQUEST: expected an array or '@param'".to_string()),
        }
    }

    // ---------------------------------------------------------------------
    // Blocks
    // ---------------------------------------------------------------------

    fn compile_block(&mut self, q: &V2Query, outer: Option<&FieldCtx>) -> Result<Block, String> {
        if self.depth >= MAX_BLOCK_DEPTH {
            return Err("BAD_REQUEST: query nesting is too deep".to_string());
        }
        self.depth += 1;
        let result = self.compile_block_inner(q, outer);
        self.depth -= 1;
        result
    }

    fn compile_block_inner(
        &mut self,
        q: &V2Query,
        outer: Option<&FieldCtx>,
    ) -> Result<Block, String> {
        let alias = self.next_alias("c");
        let root = self.depth == 1 && outer.is_none();
        let source = self.resolve_source(q, &alias, root)?;

        let mut ctx = FieldCtx::new(source.source.clone());
        ctx.columns = source.columns.clone();
        ctx.numeric = source.numeric.clone();
        ctx.collection = source.collection.clone();

        let mut joins: Vec<String> = Vec::new();
        let mut lateral: Vec<(String, String)> = Vec::new();

        let specs: Vec<(String, ExpandSpec)> = q
            .expand
            .iter()
            .map(|(name, spec)| (name.clone(), spec.clone()))
            .collect();
        for (name, spec) in specs {
            match spec {
                ExpandSpec::Relation(relation) => {
                    if let Some((joined, numeric)) = self.compile_relation_expand(
                        &name,
                        &relation,
                        &ctx,
                        &mut joins,
                        &mut lateral,
                    )? {
                        ctx.expands.insert(name.clone(), joined);
                        ctx.expand_numeric.insert(name, numeric);
                    }
                }
                ExpandSpec::Lateral { query } => {
                    let sql = self.compile_lateral(&query, &ctx)?;
                    lateral.push((name, sql));
                }
            }
        }

        let where_sql = self.build_where(&source, q, &ctx, outer)?;

        let block = if !q.group_by.is_empty() || !q.aggregate.is_empty() {
            self.compile_grouped(
                q,
                &ctx,
                &source.from_sql,
                &joins,
                where_sql.as_deref(),
                outer,
            )?
        } else {
            let (items, columns) = self.compile_projection(q, &ctx, outer, &lateral)?;
            let mut sql = format!(
                "SELECT {} FROM {}{}",
                items.join(", "),
                source.from_sql,
                joins.join("")
            );
            if let Some(where_sql) = &where_sql {
                sql.push_str(" WHERE ");
                sql.push_str(where_sql);
            }
            Block {
                sql,
                json: false,
                columns,
            }
        };

        let block = self.compile_windows(q, block, outer)?;
        self.finish(block, q)
    }

    fn build_where(
        &mut self,
        source: &ResolvedSource,
        q: &V2Query,
        ctx: &FieldCtx,
        outer: Option<&FieldCtx>,
    ) -> Result<Option<String>, String> {
        let mut parts = Vec::new();
        if let Some(predicate) = &source.predicate {
            parts.push(predicate.clone());
        }
        if let Some(filter) = &q.filter
            && let Some(sql) = self.compile_filter(filter, ctx, outer)?
        {
            parts.push(sql);
        }
        Ok(if parts.is_empty() {
            None
        } else {
            Some(parts.join(" AND "))
        })
    }

    fn compile_projection(
        &mut self,
        q: &V2Query,
        ctx: &FieldCtx,
        outer: Option<&FieldCtx>,
        lateral: &[(String, String)],
    ) -> Result<(Vec<String>, Vec<String>), String> {
        let mut items = Vec::new();
        let mut columns = Vec::new();

        match &q.select {
            SelectSpec::List(fields) if fields.is_empty() => {
                default_projection(&mut items, &mut columns, ctx)?;
            }
            SelectSpec::List(fields) => {
                for field in fields {
                    // `*` keeps the v1 meaning: every column of the row.
                    if field == "*" {
                        default_projection(&mut items, &mut columns, ctx)?;
                        continue;
                    }
                    let sql = self.field_sql(field, ctx, outer)?;
                    let name = field.rsplit('.').next().unwrap_or(field).to_string();
                    items.push(format!("{} AS {}", sql, quote_ident(&name)));
                    columns.push(name);
                }
            }
            SelectSpec::Map(map) => {
                for (name, expr) in map {
                    if !is_valid_ident(name) {
                        return Err(format!("BAD_REQUEST: invalid output name '{name}'"));
                    }
                    let sql = self.compile_expr(expr, ctx, outer)?;
                    items.push(format!("{} AS {}", sql, quote_ident(name)));
                    columns.push(name.clone());
                }
            }
        }

        for (name, sql) in lateral {
            if columns.contains(name) {
                continue;
            }
            items.push(format!("{} AS {}", sql, quote_ident(name)));
            columns.push(name.clone());
        }

        if items.is_empty() {
            return Err("BAD_REQUEST: query projects no columns".to_string());
        }
        Ok((items, columns))
    }

    fn compile_grouped(
        &mut self,
        q: &V2Query,
        ctx: &FieldCtx,
        from_sql: &str,
        joins: &[String],
        where_sql: Option<&str>,
        outer: Option<&FieldCtx>,
    ) -> Result<Block, String> {
        let mut items = Vec::new();
        let mut columns = Vec::new();
        let mut group_exprs = Vec::new();

        for key in &q.group_by {
            let (expr, name) = match key {
                GroupByKey::Field(field) => (self.field_sql(field, ctx, outer)?, key.output_name()),
                GroupByKey::Expr { expr, alias } => {
                    (self.compile_value(expr, ctx, outer)?, alias.clone())
                }
            };
            if !is_valid_ident(&name) {
                return Err(format!("BAD_REQUEST: invalid group name '{name}'"));
            }
            group_exprs.push(expr.clone());
            // An explicit `select` decides the projection; otherwise the keys are
            // the projection (the v1 behaviour).
            if q.select.is_empty() {
                items.push(format!("{} AS {}", expr, quote_ident(&name)));
                columns.push(name);
            }
        }

        if !q.select.is_empty() {
            let (select_items, select_columns) = self.compile_projection(q, ctx, outer, &[])?;
            items.extend(select_items);
            columns.extend(select_columns);
        }

        for (name, aggregate) in &q.aggregate {
            if !is_valid_ident(name) {
                return Err(format!("BAD_REQUEST: invalid aggregate name '{name}'"));
            }
            let expr = self.compile_agg(aggregate, ctx, outer)?;
            items.push(format!("{} AS {}", expr, quote_ident(name)));
            columns.push(name.clone());
        }

        if items.is_empty() {
            return Err(
                "BAD_REQUEST: grouping requires 'groupBy' keys or 'aggregate' values".to_string(),
            );
        }

        let mut sql = format!(
            "SELECT {} FROM {}{}",
            items.join(", "),
            from_sql,
            joins.join("")
        );
        if let Some(where_sql) = where_sql {
            sql.push_str(" WHERE ");
            sql.push_str(where_sql);
        }
        if !group_exprs.is_empty() {
            sql.push_str(&format!(" GROUP BY {}", group_exprs.join(", ")));
        }

        let mut block = Block {
            sql,
            json: false,
            columns,
        };

        if let Some(having) = &q.having {
            let alias = self.next_alias("h");
            let mut having_ctx = FieldCtx::new(SqlSource::new(alias.clone(), false));
            having_ctx.columns = Some(block.columns.iter().cloned().collect());
            let predicate = self
                .compile_filter(having, &having_ctx, None)?
                .ok_or_else(|| "BAD_REQUEST: 'having' cannot be empty".to_string())?;
            block = Block {
                sql: format!(
                    "SELECT * FROM ({}) {} WHERE {}",
                    block.sql, alias, predicate
                ),
                json: false,
                columns: block.columns.clone(),
            };
        }

        Ok(block)
    }

    fn compile_agg(
        &mut self,
        aggregate: &AggExpr,
        ctx: &FieldCtx,
        outer: Option<&FieldCtx>,
    ) -> Result<String, String> {
        let (func, expr) = match aggregate {
            AggExpr::Sum { expr } => ("SUM", expr),
            AggExpr::Avg { expr } => ("AVG", expr),
            AggExpr::Min { expr } => ("MIN", expr),
            AggExpr::Max { expr } => ("MAX", expr),
            AggExpr::Count { expr } => ("COUNT", expr),
            AggExpr::CountDistinct { expr } => ("COUNT_DISTINCT", expr),
        };
        let inner = self.compile_value(expr, ctx, outer)?;
        Ok(match func {
            "COUNT_DISTINCT" => format!("COUNT(DISTINCT {})", inner),
            "COUNT" => format!("COUNT({})", inner),
            _ => format!("{}(CAST({} AS REAL))", func, inner),
        })
    }

    fn compile_windows(
        &mut self,
        q: &V2Query,
        block: Block,
        outer: Option<&FieldCtx>,
    ) -> Result<Block, String> {
        if q.window.is_empty() {
            return Ok(block);
        }

        let alias = self.next_alias("w");
        let mut window_ctx = FieldCtx::new(SqlSource::new(alias.clone(), false));
        window_ctx.columns = Some(block.columns.iter().cloned().collect());

        let mut items = vec![format!("{}.*", alias)];
        let mut columns = block.columns.clone();
        let mut custom: Vec<(String, Value)> = Vec::new();

        for (name, spec) in &q.window {
            if !is_valid_ident(name) {
                return Err(format!("BAD_REQUEST: invalid window name '{name}'"));
            }
            if spec.func.eq_ignore_ascii_case("custom") {
                let expr = spec.expr.clone().ok_or_else(|| {
                    format!("BAD_REQUEST: window '{name}' is custom but has no 'expr'")
                })?;
                custom.push((name.clone(), expr));
                continue;
            }
            let sql = self.compile_window_fn(name, spec, &window_ctx)?;
            items.push(format!("{} AS {}", sql, quote_ident(name)));
            columns.push(name.clone());
        }

        let mut current = Block {
            sql: format!("SELECT {} FROM ({}) {}", items.join(", "), block.sql, alias),
            json: false,
            columns,
        };

        if !custom.is_empty() {
            let custom_alias = self.next_alias("x");
            let mut custom_ctx = FieldCtx::new(SqlSource::new(custom_alias.clone(), false));
            custom_ctx.columns = Some(current.columns.iter().cloned().collect());

            let mut items = vec![format!("{}.*", custom_alias)];
            let mut columns = current.columns.clone();
            for (name, expr) in custom {
                let sql = self.compile_value(&expr, &custom_ctx, outer)?;
                items.push(format!("{} AS {}", sql, quote_ident(&name)));
                columns.push(name);
            }
            current = Block {
                sql: format!(
                    "SELECT {} FROM ({}) {}",
                    items.join(", "),
                    current.sql,
                    custom_alias
                ),
                json: false,
                columns,
            };
        }

        Ok(current)
    }

    fn compile_window_fn(
        &mut self,
        name: &str,
        spec: &WindowSpec,
        ctx: &FieldCtx,
    ) -> Result<String, String> {
        let func = spec.func.to_ascii_lowercase();
        let aggregate = matches!(func.as_str(), "sum" | "avg" | "min" | "max" | "count");
        let over = self.window_over(spec, ctx, aggregate)?;
        let field = match &spec.field {
            Some(field) => Some(self.field_sql(field, ctx, None)?),
            None => None,
        };

        Ok(match func.as_str() {
            "row_number" => format!("ROW_NUMBER() OVER ({})", over),
            "rank" => format!("RANK() OVER ({})", over),
            "dense_rank" => format!("DENSE_RANK() OVER ({})", over),
            "sum" | "avg" | "min" | "max" | "count" => {
                let field = field
                    .ok_or_else(|| format!("BAD_REQUEST: window '{name}' requires a 'field'"))?;
                match func.as_str() {
                    "sum" => format!("SUM(CAST({} AS REAL)) OVER ({})", field, over),
                    "avg" => format!("AVG(CAST({} AS REAL)) OVER ({})", field, over),
                    "count" => format!("COUNT({}) OVER ({})", field, over),
                    other => format!("{}({}) OVER ({})", other.to_ascii_uppercase(), field, over),
                }
            }
            "lag" | "lead" | "first_value" | "last_value" => {
                let field = field
                    .ok_or_else(|| format!("BAD_REQUEST: window '{name}' requires a 'field'"))?;
                format!("{}({}) OVER ({})", func.to_ascii_uppercase(), field, over)
            }
            other => {
                return Err(format!(
                    "BAD_REQUEST: unsupported window function '{other}'"
                ));
            }
        })
    }

    fn window_over(
        &mut self,
        spec: &WindowSpec,
        ctx: &FieldCtx,
        allow_frame: bool,
    ) -> Result<String, String> {
        let mut parts = Vec::new();

        if !spec.partition_by.is_empty() {
            let mut columns = Vec::with_capacity(spec.partition_by.len());
            for field in &spec.partition_by {
                columns.push(self.field_sql(field, ctx, None)?);
            }
            parts.push(format!("PARTITION BY {}", columns.join(", ")));
        }

        if !spec.order_by.is_empty() {
            let mut columns = Vec::new();
            for entry in &spec.order_by {
                for (field, direction) in entry {
                    let column = self.field_sql(field, ctx, None)?;
                    columns.push(format!("{} {}", column, sort_direction(direction)?));
                }
            }
            if !columns.is_empty() {
                parts.push(format!("ORDER BY {}", columns.join(", ")));
            }
        }

        // A frame clause is only meaningful (and only accepted by SQLite) for
        // aggregate window functions.
        if allow_frame && let Some(frame) = &spec.frame {
            let start = match frame.preceding {
                Some(0) => "CURRENT ROW".to_string(),
                Some(n) => format!("{} PRECEDING", n),
                None => "UNBOUNDED PRECEDING".to_string(),
            };
            let end = match frame.following {
                Some(0) => "CURRENT ROW".to_string(),
                Some(n) => format!("{} FOLLOWING", n),
                None => "UNBOUNDED FOLLOWING".to_string(),
            };
            parts.push(format!("ROWS BETWEEN {} AND {}", start, end));
        }

        Ok(parts.join(" "))
    }

    fn compile_relation_expand(
        &mut self,
        name: &str,
        relation: &ExpandRelation,
        ctx: &FieldCtx,
        joins: &mut Vec<String>,
        lateral: &mut Vec<(String, String)>,
    ) -> Result<Option<(SqlSource, HashSet<String>)>, String> {
        let base = ctx.source()?.clone();
        let base_name = ctx.collection.clone().ok_or_else(|| {
            format!("BAD_REQUEST: cannot expand '{name}' from a non-collection source")
        })?;
        let base_collection = self
            .collections
            .iter()
            .find(|c| c.name == base_name)
            .cloned()
            .ok_or_else(|| format!("BAD_REQUEST: collection '{base_name}' not found"))?;
        let schema = base_collection.schema.clone().unwrap_or_default();

        // Forward relation: this collection holds the foreign key.
        if let Some(definition) = schema.relations.get(name).cloned() {
            let target = self
                .collections
                .iter()
                .find(|c| c.name == definition.target_collection)
                .cloned()
                .ok_or_else(|| {
                    format!(
                        "BAD_REQUEST: relation '{name}' targets unknown collection '{}'",
                        definition.target_collection
                    )
                })?;
            let alias = self.next_alias("e");
            let numeric = numeric_fields(&target.schema);

            match definition.relation_type {
                RelationType::One => {
                    let mut on = format!(
                        "{}._collection_id = {} AND {}._id = json_extract({}._data, '$.{}')",
                        alias, target.id, alias, base.alias, name
                    );
                    if let Some(rls) = self.rls_predicate(&target.name, &alias)? {
                        on.push_str(&format!(" AND ({})", rls));
                    }
                    if let Some(filter) = &relation.filter {
                        let mut target_ctx = FieldCtx::new(SqlSource::new(alias.clone(), true));
                        target_ctx.numeric = numeric.clone();
                        target_ctx.collection = Some(target.name.clone());
                        if let Some(sql) = self.compile_filter(filter, &target_ctx, None)? {
                            on.push_str(&format!(" AND ({})", sql));
                        }
                    }
                    let kind = if relation.required {
                        "JOIN"
                    } else {
                        "LEFT JOIN"
                    };
                    joins.push(format!(" {} _records {} ON {}", kind, alias, on));
                    Ok(Some((SqlSource::new(alias, true), numeric)))
                }
                RelationType::Many => {
                    let record_alias = self.next_alias("e");
                    let mut condition = format!(
                        "r.origin_rec_id = {}._id AND r.origin_col_id = {} AND r.rel_name = '{}'",
                        base.alias,
                        base_collection.id,
                        name.replace('\'', "''")
                    );
                    if let Some(rls) = self.rls_predicate(&target.name, &record_alias)? {
                        condition.push_str(&format!(" AND ({})", rls));
                    }
                    let object = json_object_for(&record_alias, relation);
                    lateral.push((
                        name.to_string(),
                        format!(
                            "COALESCE((SELECT json_group_array({}) FROM _relations r JOIN _records {} ON {}._id = r.target_rec_id WHERE {}), json('[]'))",
                            object, record_alias, record_alias, condition
                        ),
                    ));
                    Ok(None)
                }
            }
        } else {
            // Reverse relation: another collection points at this one.
            let mut found: Option<(Collection, String, RelationType)> = None;
            for candidate in &self.collections {
                let Some(candidate_schema) = &candidate.schema else {
                    continue;
                };
                for (relation_name, definition) in &candidate_schema.relations {
                    if definition.target_collection != base_name {
                        continue;
                    }
                    if name != candidate.name && name != relation_name {
                        continue;
                    }
                    found = Some((
                        candidate.clone(),
                        relation_name.clone(),
                        definition.relation_type.clone(),
                    ));
                    break;
                }
                if found.is_some() {
                    break;
                }
            }

            let (child, relation_name, relation_type) = found.ok_or_else(|| {
                format!("BAD_REQUEST: relation '{name}' not found on '{base_name}'")
            })?;
            let numeric = numeric_fields(&child.schema);
            let alias = self.next_alias("e");

            match relation_type {
                RelationType::One => {
                    let link = self.next_alias("r");
                    let on = format!(
                        "{}.target_rec_id = {}._id AND {}.target_col_id = {} AND {}.origin_col_id = {} AND {}.rel_name = '{}'",
                        link,
                        base.alias,
                        link,
                        base_collection.id,
                        link,
                        child.id,
                        link,
                        relation_name.replace('\'', "''")
                    );
                    joins.push(format!(" LEFT JOIN _relations {} ON {}", link, on));

                    let mut join = format!(
                        " LEFT JOIN _records {} ON {}._id = {}.origin_rec_id",
                        alias, alias, link
                    );
                    if let Some(rls) = self.rls_predicate(&child.name, &alias)? {
                        join.push_str(&format!(" AND ({})", rls));
                    }
                    joins.push(join);
                    Ok(Some((SqlSource::new(alias, true), numeric)))
                }
                RelationType::Many => {
                    let record_alias = self.next_alias("e");
                    let mut condition = format!(
                        "r.target_rec_id = {}._id AND r.target_col_id = {} AND r.origin_col_id = {} AND r.rel_name = '{}'",
                        base.alias,
                        base_collection.id,
                        child.id,
                        relation_name.replace('\'', "''")
                    );
                    if let Some(rls) = self.rls_predicate(&child.name, &record_alias)? {
                        condition.push_str(&format!(" AND ({})", rls));
                    }
                    let object = json_object_for(&record_alias, relation);
                    lateral.push((
                        name.to_string(),
                        format!(
                            "COALESCE((SELECT json_group_array({}) FROM _relations r JOIN _records {} ON {}._id = r.origin_rec_id WHERE {}), json('[]'))",
                            object, record_alias, record_alias, condition
                        ),
                    ));
                    Ok(None)
                }
            }
        }
    }

    fn compile_lateral(&mut self, query: &V2Query, ctx: &FieldCtx) -> Result<String, String> {
        let columns: Vec<String> = match &query.select {
            SelectSpec::Map(map) => map.keys().cloned().collect(),
            SelectSpec::List(fields) if !fields.is_empty() => fields
                .iter()
                .map(|field| field.rsplit('.').next().unwrap_or(field).to_string())
                .collect(),
            _ => {
                return Err("BAD_REQUEST: '@lateral' requires an explicit 'select'".to_string());
            }
        };

        let block = self.compile_block(query, Some(ctx))?;
        let alias = self.next_alias("l");
        let mut pairs = Vec::with_capacity(columns.len());
        for column in &columns {
            pairs.push(format!(
                "'{}', {}.{}",
                column.replace('\'', "''"),
                alias,
                quote_ident(column)
            ));
        }

        Ok(format!(
            "COALESCE((SELECT json_group_array(json_object({})) FROM ({}) {}), json('[]'))",
            pairs.join(", "),
            block.sql,
            alias
        ))
    }

    fn compile_order_by(&self, spec: &OrderBySpec, ctx: &FieldCtx) -> Result<String, String> {
        let mut parts = Vec::new();
        match spec {
            OrderBySpec::Compact(text) => {
                for raw in text.split(',') {
                    let raw = raw.trim();
                    if raw.is_empty() {
                        continue;
                    }
                    let (field, direction) = if let Some(stripped) = raw.strip_prefix('-') {
                        (stripped, "DESC")
                    } else if let Some(stripped) = raw.strip_prefix('+') {
                        (stripped, "ASC")
                    } else {
                        (raw, "ASC")
                    };
                    let column = self.field_sql(field, ctx, None)?;
                    parts.push(format!("{} {}", column, direction));
                }
            }
            OrderBySpec::Explicit(entries) => {
                for entry in entries {
                    for (field, direction) in entry {
                        let column = self.field_sql(field, ctx, None)?;
                        parts.push(format!("{} {}", column, sort_direction(direction)?));
                    }
                }
            }
        }

        if parts.is_empty() {
            return Err("BAD_REQUEST: 'orderBy' is empty".to_string());
        }
        Ok(parts.join(", "))
    }

    fn finish(&mut self, block: Block, q: &V2Query) -> Result<Block, String> {
        let needs_outer =
            q.distinct || q.order_by.is_some() || q.limit.is_some() || q.offset.is_some();
        if !needs_outer {
            return Ok(block);
        }

        let alias = self.next_alias("f");
        let mut sql = format!(
            "SELECT {}* FROM ({}) {}",
            if q.distinct { "DISTINCT " } else { "" },
            block.sql,
            alias
        );

        if let Some(order) = &q.order_by {
            let mut ctx = FieldCtx::new(SqlSource::new(alias.clone(), false));
            ctx.columns = Some(block.columns.iter().cloned().collect());
            let order_sql = self.compile_order_by(order, &ctx)?;
            sql.push_str(&format!(" ORDER BY {}", order_sql));
        }

        let limit = q.limit.unwrap_or(MAX_ROWS).min(MAX_ROWS);
        sql.push_str(&format!(" LIMIT {}", limit));
        if let Some(offset) = q.offset {
            sql.push_str(&format!(" OFFSET {}", offset));
        }

        Ok(Block {
            sql,
            json: false,
            columns: block.columns,
        })
    }

    // ---------------------------------------------------------------------
    // CTE bodies
    // ---------------------------------------------------------------------

    fn compile_cte(&mut self, name: &str, def: &CteDefinition) -> Result<Block, String> {
        match def {
            CteDefinition::Query(inner) => self.compile_block(inner, None),
            CteDefinition::Recursive { spec } => self.compile_recursive(name, spec),
            CteDefinition::UnionAll { spec } => self.compile_setop(spec, "UNION ALL"),
            CteDefinition::Union { spec } => self.compile_setop(spec, "UNION"),
            CteDefinition::Intersect { spec } => self.compile_setop(spec, "INTERSECT"),
            CteDefinition::Except { spec } => self.compile_setop(spec, "EXCEPT"),
        }
    }

    fn compile_setop(&mut self, spec: &SetOpSpec, operator: &str) -> Result<Block, String> {
        if spec.branches.is_empty() {
            return Err("BAD_REQUEST: set operation requires at least one branch".to_string());
        }
        let mut parts = Vec::with_capacity(spec.branches.len());
        let mut columns = Vec::new();
        for branch in &spec.branches {
            let block = self.compile_block(branch, None)?;
            if columns.is_empty() {
                columns = block.columns.clone();
            }
            parts.push(format!("SELECT * FROM ({})", block.sql));
        }
        Ok(Block {
            sql: parts.join(&format!(" {} ", operator)),
            json: false,
            columns,
        })
    }

    fn compile_recursive(&mut self, name: &str, spec: &RecursiveCte) -> Result<Block, String> {
        // A recursive CTE is a compound SELECT, and SQLite rejects DISTINCT,
        // ORDER BY and LIMIT on an individual arm.
        let base_is_plain = spec.base.limit.is_none()
            && spec.base.offset.is_none()
            && spec.base.order_by.is_none()
            && !spec.base.distinct;
        if !base_is_plain {
            return Err("BAD_REQUEST: recursive base cannot limit or sort".to_string());
        }

        let base = self.compile_block(&spec.base, None)?;
        let columns = base.columns.clone();
        if columns.is_empty() {
            return Err("BAD_REQUEST: recursive CTE base must project named columns".to_string());
        }
        // The step resolves `"<cte>.<column>"` references, so the column list
        // has to be registered before the step compiles.
        self.cte_columns.insert(name.to_string(), columns.clone());

        let step_alias = self.next_alias("r");
        let step_collection = self
            .collections
            .iter()
            .find(|c| c.name == spec.step.collection)
            .cloned()
            .ok_or_else(|| {
                format!(
                    "BAD_REQUEST: collection '{}' not found",
                    spec.step.collection
                )
            })?;

        let mut predicate = format!("{}._collection_id = {}", step_alias, step_collection.id);
        if let Some(rls) = self.rls_predicate(&step_collection.name, &step_alias)? {
            predicate.push_str(&format!(" AND ({})", rls));
        }

        let mut ctx = FieldCtx::new(SqlSource::new(step_alias.clone(), true));
        ctx.numeric = numeric_fields(&step_collection.schema);
        ctx.collection = Some(step_collection.name.clone());
        ctx.expands.insert(
            spec.step.join.collection.clone(),
            SqlSource::new(name, false),
        );
        ctx.expands.insert(
            spec.step.collection.clone(),
            SqlSource::new(step_alias.clone(), true),
        );

        let mut items = Vec::new();
        match &spec.step.select {
            SelectSpec::Map(map) => {
                for (output, expr) in map {
                    let sql = self.compile_expr(expr, &ctx, None)?;
                    items.push(format!("{} AS {}", sql, quote_ident(output)));
                }
            }
            SelectSpec::List(fields) => {
                for field in fields {
                    let sql = self.field_sql(field, &ctx, None)?;
                    let output = field.rsplit('.').next().unwrap_or(field);
                    items.push(format!("{} AS {}", sql, quote_ident(output)));
                }
            }
        }
        if items.is_empty() {
            return Err("BAD_REQUEST: recursive step must project columns".to_string());
        }

        let mut conditions = Vec::new();
        for (left, right) in &spec.step.join.on {
            let left_sql = self.field_sql(left, &ctx, None)?;
            let right_sql = self.compile_value(right, &ctx, None)?;
            conditions.push(format!("{} = {}", left_sql, right_sql));
        }
        if conditions.is_empty() {
            return Err("BAD_REQUEST: recursive step join requires an 'on' condition".to_string());
        }

        let mut step_sql = format!(
            "SELECT {} FROM _records {} JOIN \"{}\" ON {}",
            items.join(", "),
            step_alias,
            spec.step.join.collection,
            conditions.join(" AND ")
        );

        let mut where_parts = vec![predicate];
        if let Some(filter) = &spec.step.filter
            && let Some(sql) = self.compile_filter(filter, &ctx, None)?
        {
            where_parts.push(sql);
        }
        step_sql.push_str(&format!(" WHERE {}", where_parts.join(" AND ")));
        if let Some(limit) = spec.step.limit {
            step_sql.push_str(&format!(" LIMIT {}", limit));
        }

        let operator = if spec.union_all { "UNION ALL" } else { "UNION" };
        Ok(Block {
            sql: format!("{}\n{}\n{}", base.sql, operator, step_sql),
            json: false,
            columns,
        })
    }
}

/// Default projection: the record columns for a collection, every column for a
/// stage. Used by an empty `select` and by `select: ["*"]`.
fn default_projection(
    items: &mut Vec<String>,
    columns: &mut Vec<String>,
    ctx: &FieldCtx,
) -> Result<(), String> {
    let source = ctx.source()?.clone();
    if source.json {
        items.push(format!("{}._id AS \"id\"", source.alias));
        items.push(format!("json({}._data) AS \"data\"", source.alias));
        items.push(format!("{}._created AS \"created\"", source.alias));
        items.push(format!("{}._updated AS \"updated\"", source.alias));
        for name in ["id", "data", "created", "updated"] {
            columns.push(name.to_string());
        }
    } else {
        items.push(format!("{}.*", source.alias));
        if let Some(known) = &ctx.columns {
            let mut names: Vec<String> = known.iter().cloned().collect();
            names.sort();
            columns.extend(names);
        }
    }
    Ok(())
}

fn sort_direction(direction: &str) -> Result<&'static str, String> {
    match direction.to_ascii_lowercase().as_str() {
        "asc" => Ok("ASC"),
        "desc" => Ok("DESC"),
        other => Err(format!("BAD_REQUEST: invalid sort direction '{other}'")),
    }
}

fn json_object_for(alias: &str, relation: &ExpandRelation) -> String {
    let mut pairs = vec![
        format!("'id', {}._id", alias),
        format!("'data', json({}._data)", alias),
        format!("'created', {}._created", alias),
        format!("'updated', {}._updated", alias),
    ];
    for (output, field) in &relation.select {
        pairs.push(format!(
            "'{}', json_extract({}._data, '$.{}')",
            output.replace('\'', "''"),
            alias,
            field.replace('\'', "''")
        ));
    }
    format!("json_object({})", pairs.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_follow_the_documented_pattern() {
        assert!(is_valid_ident("orders"));
        assert!(is_valid_ident("_private"));
        assert!(is_valid_ident("a1_b2"));
        assert!(!is_valid_ident("1orders"));
        assert!(!is_valid_ident("orders;drop"));
        assert!(!is_valid_ident("a-b"));
        assert!(!is_valid_ident(""));
    }

    #[test]
    fn paths_are_validated_segment_by_segment() {
        assert!(validate_path("meta.author.name").is_ok());
        assert!(validate_path("meta.author name").is_err());
        assert!(validate_path("a.b;c").is_err());
    }

    #[test]
    fn intervals_shift_backwards() {
        let base = chrono::DateTime::parse_from_rfc3339("2026-06-15T12:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let shifted = shift_datetime(base, "month", -6).unwrap();
        assert_eq!(shifted.to_rfc3339(), "2025-12-15T12:00:00+00:00");
        let next_day = shift_datetime(base, "day", 1).unwrap();
        assert_eq!(next_day.to_rfc3339(), "2026-06-16T12:00:00+00:00");
    }

    #[test]
    fn now_param_resolves_to_rfc3339() {
        let now = chrono::Utc::now();
        let resolved = resolve_param_value(&serde_json::json!({ "@now": true }), now).unwrap();
        assert!(resolved.as_str().unwrap().contains('T'));
    }

    #[test]
    fn nested_interval_anchors_are_resolved() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-03-31T00:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let resolved = resolve_param_value(
            &serde_json::json!({
                "@interval": { "unit": "month", "amount": -1, "anchor": { "@now": true } }
            }),
            now,
        )
        .unwrap();
        assert_eq!(resolved.as_str().unwrap(), "2026-02-28T00:00:00+00:00");
    }
}
