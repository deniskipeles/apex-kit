use super::super::traits::IntoSqlVal;
use crate::batching;
use crate::models::schema::CollectionSchema;
use crate::models::{Collection, Record};
use rusqlite::{Connection, Row};
use std::collections::{HashMap, HashSet};

pub fn row_to_collection(
    row: &Row,
) -> std::result::Result<Collection, Box<dyn std::error::Error + Send + Sync>> {
    let schema_str: Option<String> = row.get(2)?;
    let schema = match schema_str {
        Some(s) => serde_json::from_str(&s)?,
        None => None,
    };
    let index: Option<String> = row.get(3).ok();

    Ok(Collection {
        id: row.get(0)?,
        name: row.get(1)?,
        schema,
        index,
    })
}

pub fn row_to_record(
    row: &Row,
) -> std::result::Result<Record, Box<dyn std::error::Error + Send + Sync>> {
    let id = row.get(0)?;

    let val_data = row
        .get_ref(1)
        .map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)?;

    // OPTIMIZED: If the data is stored in SQLite's native JSONB format (Blob),
    // deserialize it directly into a serde_json::Value without converting to a string first.
    let data: serde_json::Value = match val_data {
        rusqlite::types::ValueRef::Blob(b) => {
            // Directly deserialize from the SQLite JSONB binary slice
            match serde_sqlite_jsonb::from_slice(b) {
                Ok(val) => val,
                Err(_) => {
                    // Fallback: If it's a standard text blob masquerading as a blob, try standard parsing
                    serde_json::from_slice(b).unwrap_or(serde_json::json!({}))
                }
            }
        }
        rusqlite::types::ValueRef::Text(s) => {
            // Fallback for legacy text data or if the query used `json(_data)`
            serde_json::from_str(std::str::from_utf8(s).unwrap_or("{}"))?
        }
        _ => serde_json::json!({}),
    };

    let expand = if let Ok(val_expand) = row.get_ref(2) {
        match val_expand {
            rusqlite::types::ValueRef::Blob(b) => match serde_sqlite_jsonb::from_slice(b) {
                Ok(val) => Some(val),
                Err(_) => Some(serde_json::from_slice(b).unwrap_or(serde_json::json!({}))),
            },
            rusqlite::types::ValueRef::Text(s) => Some(serde_json::from_str(
                std::str::from_utf8(s).unwrap_or("{}"),
            )?),
            _ => None,
        }
    } else {
        None
    };

    let created: String = row.get(3).unwrap_or_else(|_| "".to_string());
    let updated: String = row.get(4).unwrap_or_else(|_| "".to_string());

    Ok(Record {
        id,
        data,
        expand,
        created,
        updated,
    })
}

pub fn calculate_dir_size(path: &std::path::Path) -> std::io::Result<u64> {
    let mut total_size = 0;
    if path.is_dir() {
        for entry in std::fs::read_dir(path)? {
            let entry = entry?;
            let metadata = entry.metadata()?;
            if metadata.is_dir() {
                total_size += calculate_dir_size(&entry.path())?;
            } else {
                total_size += metadata.len();
            }
        }
    } else if path.exists() {
        total_size = path.metadata()?.len();
    }
    Ok(total_size)
}

/// One schema-managed index on `_records`.
///
/// `fields` is the JSON array stored in `_applied_indexes`; it changes when a
/// field is renamed, which is how a rename forces an index rebuild even though
/// the index name (built from the stable `uid`) does not change.
pub struct IndexPlan {
    pub name: String,
    pub kind: &'static str,
    pub fields: String,
    pub create_sql: String,
    pub dup_check_sql: Option<String>,
}

pub type IndexResult = std::result::Result<(), Box<dyn std::error::Error + Send + Sync>>;

/// FNV-1a. Stable across restarts, platforms and toolchain upgrades, so a
/// composite index keeps its name without pulling in a hashing crate.
fn short_hash(input: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in input.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{:08x}", (hash ^ (hash >> 32)) as u32)
}

fn json_expr(field: &str) -> String {
    format!("json_extract(_data, '$.{}')", field)
}

fn field_uid(schema: &CollectionSchema, name: &str) -> Option<String> {
    schema
        .fields
        .get(name)
        .map(|f| f.uid.clone())
        .or_else(|| schema.relations.get(name).map(|r| r.uid.clone()))
}

fn not_null_predicate(exprs: &[String]) -> String {
    exprs
        .iter()
        .map(|e| format!("{} IS NOT NULL", e))
        .collect::<Vec<_>>()
        .join(" AND ")
}

fn single_field_plan(
    col_id: i64,
    prefix: &str,
    kind: &'static str,
    field: &str,
    uid: &str,
    unique: bool,
) -> IndexPlan {
    let name = format!("{}_{}_{}", prefix, col_id, uid);
    let expr = json_expr(field);
    // `WHERE collection_id = n` keeps one collection's values from colliding
    // with another's; `IS NOT NULL` keeps missing values out of the constraint.
    let predicate = if unique {
        format!("_collection_id = {} AND {} IS NOT NULL", col_id, expr)
    } else {
        format!("_collection_id = {}", col_id)
    };
    let unique_kw = if unique { "UNIQUE " } else { "" };

    IndexPlan {
        create_sql: format!(
            "CREATE {}INDEX IF NOT EXISTS \"{}\" ON _records ({}) WHERE {}",
            unique_kw, name, expr, predicate
        ),
        dup_check_sql: unique.then(|| {
            format!(
                "SELECT 1 FROM _records WHERE _collection_id = {} AND {} GROUP BY {} HAVING COUNT(*) > 1 LIMIT 1",
                col_id,
                not_null_predicate(std::slice::from_ref(&expr)),
                expr
            )
        }),
        fields: serde_json::json!([field]).to_string(),
        name,
        kind,
    }
}

fn composite_plan(col_id: i64, group: &[String], uids: &[String]) -> IndexPlan {
    let name = format!("idx_c_{}_{}", col_id, short_hash(&uids.join(",")));
    let exprs: Vec<String> = group.iter().map(|f| json_expr(f)).collect();
    let predicate = not_null_predicate(&exprs);

    IndexPlan {
        create_sql: format!(
            "CREATE UNIQUE INDEX IF NOT EXISTS \"{}\" ON _records ({}) WHERE _collection_id = {} AND {}",
            name,
            exprs.join(", "),
            col_id,
            predicate
        ),
        dup_check_sql: Some(format!(
            "SELECT 1 FROM _records WHERE _collection_id = {} AND {} GROUP BY {} HAVING COUNT(*) > 1 LIMIT 1",
            col_id,
            predicate,
            exprs.join(", ")
        )),
        fields: serde_json::json!(group).to_string(),
        name,
        kind: "composite",
    }
}

/// Every index the schema asks for. A `unique` field or a `RelationType::One`
/// relation gets one UNIQUE index that also serves lookups, so `sql_indexed`
/// does not add a second, redundant index for the same column.
pub fn plan_indexes(col_id: i64, schema: &CollectionSchema) -> Vec<IndexPlan> {
    let mut plans = Vec::new();

    for (name, def) in &schema.fields {
        if def.unique.unwrap_or(false) {
            plans.push(single_field_plan(
                col_id, "idx_u", "unique", name, &def.uid, true,
            ));
        } else if def.sql_indexed {
            plans.push(single_field_plan(
                col_id,
                "idx_n",
                "non_unique",
                name,
                &def.uid,
                false,
            ));
        }
    }

    for (name, def) in &schema.relations {
        if def.relation_type == crate::models::schema::RelationType::One {
            plans.push(single_field_plan(
                col_id,
                "idx_ru",
                "rel_unique",
                name,
                &def.uid,
                true,
            ));
        } else if def.sql_indexed {
            plans.push(single_field_plan(
                col_id,
                "idx_n",
                "non_unique",
                name,
                &def.uid,
                false,
            ));
        }
    }

    for group in &schema.composite_unique {
        if group.len() < 2 {
            continue;
        }
        let uids: Vec<String> = group
            .iter()
            .map(|f| field_uid(schema, f).unwrap_or_default())
            .collect();
        if uids.iter().any(|u| u.is_empty()) {
            continue; // constraint names a field the schema does not define
        }
        plans.push(composite_plan(col_id, group, &uids));
    }

    plans
}

fn index_exists(conn: &Connection, name: &str) -> rusqlite::Result<bool> {
    let mut stmt = conn.prepare("SELECT 1 FROM sqlite_master WHERE type='index' AND name = ?1")?;
    stmt.exists(rusqlite::params![name])
}

fn legacy_index_col_id(name: &str) -> Option<i64> {
    name.strip_prefix("idx_col_")?
        .split('_')
        .next()?
        .parse::<i64>()
        .ok()
}

/// The DDL a schema change needs. Planned against a read connection, applied
/// through the write manager, because both share one connection mutex: holding a
/// read guard across a write would deadlock.
pub struct IndexChange {
    drop_names: Vec<String>,
    create: Vec<IndexPlan>,
    /// `(rel_name, target_col_id)` for every resolvable relation field.
    relation_fields: Vec<(String, i64)>,
}

/// Resolve a relation's `target_collection`, which is either a name or an id.
fn resolve_collection(conn: &Connection, identifier: &str) -> Option<i64> {
    if let Ok(id) = conn.query_row(
        "SELECT _id FROM _collections WHERE _name = ?1",
        rusqlite::params![identifier],
        |row| row.get::<_, i64>(0),
    ) {
        return Some(id);
    }
    let id = identifier.parse::<i64>().ok()?;
    conn.query_row(
        "SELECT _id FROM _collections WHERE _id = ?1",
        rusqlite::params![id],
        |row| row.get::<_, i64>(0),
    )
    .ok()
}

fn plan_relation_fields(conn: &Connection, schema: &CollectionSchema) -> Vec<(String, i64)> {
    schema
        .relations
        .iter()
        .filter_map(|(rel_name, def)| {
            resolve_collection(conn, &def.target_collection).map(|id| (rel_name.clone(), id))
        })
        .collect()
}

/// Diff the schema against `_applied_indexes` plus `sqlite_master`, and fail
/// before any DDL is issued when a new UNIQUE index would already be violated.
pub fn plan_index_changes(
    conn: &Connection,
    col_id: i64,
    schema: &CollectionSchema,
) -> std::result::Result<IndexChange, Box<dyn std::error::Error + Send + Sync>> {
    let plans = plan_indexes(col_id, schema);
    let relation_fields = plan_relation_fields(conn, schema);
    let mut ledger: HashMap<String, (String, String)> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT index_name, kind, fields FROM _applied_indexes WHERE collection_id = ?1",
        )?;
        let mut rows = stmt.query(rusqlite::params![col_id])?;
        while let Some(row) = rows.next()? {
            ledger.insert(row.get(0)?, (row.get(1)?, row.get(2)?));
        }
    }

    let desired: HashSet<&str> = plans.iter().map(|p| p.name.as_str()).collect();
    let mut drop_names: Vec<String> = ledger
        .keys()
        .filter(|name| !desired.contains(name.as_str()))
        .cloned()
        .collect();

    // Pre-ledger indexes (`idx_col_*`) are invisible to the ledger, so they are
    // dropped on sight for this collection.
    {
        let mut stmt = conn.prepare(
            "SELECT name FROM sqlite_master WHERE type='index' AND tbl_name='_records' AND name LIKE 'idx_col_%'",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let name: String = row.get(0)?;
            if legacy_index_col_id(&name) == Some(col_id) && !drop_names.contains(&name) {
                drop_names.push(name);
            }
        }
    }

    let mut create = Vec::new();
    for plan in plans {
        let unchanged = ledger
            .get(&plan.name)
            .map(|(kind, fields)| kind.as_str() == plan.kind && *fields == plan.fields)
            .unwrap_or(false);
        let exists = index_exists(conn, &plan.name)?;

        if unchanged && exists {
            continue;
        }
        if exists && !drop_names.contains(&plan.name) {
            drop_names.push(plan.name.clone());
        }
        if let Some(dup_sql) = &plan.dup_check_sql {
            let mut stmt = conn.prepare(dup_sql)?;
            if stmt.exists([])? {
                return Err(Box::new(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    format!(
                        "Cannot enforce uniqueness on {}: duplicate values already exist in this collection.",
                        plan.fields
                    ),
                )));
            }
        }
        create.push(plan);
    }

    Ok(IndexChange {
        drop_names,
        create,
        relation_fields,
    })
}

const UPSERT_LEDGER: &str = "INSERT INTO _applied_indexes (index_name, collection_id, kind, fields) \
     VALUES (?1, ?2, ?3, ?4) \
     ON CONFLICT(index_name) DO UPDATE SET \
     collection_id = excluded.collection_id, kind = excluded.kind, fields = excluded.fields";

fn batcher_err(e: String) -> Box<dyn std::error::Error + Send + Sync> {
    Box::new(std::io::Error::other(e))
}

pub async fn apply_index_changes(
    batcher: &batching::WriteManager,
    col_id: i64,
    change: IndexChange,
) -> IndexResult {
    for name in change.drop_names {
        batcher
            .execute(format!("DROP INDEX IF EXISTS \"{}\"", name), vec![])
            .await
            .map_err(batcher_err)?;
        batcher
            .execute(
                "DELETE FROM _applied_indexes WHERE index_name = ?1".into(),
                vec![name.into_val()],
            )
            .await
            .map_err(batcher_err)?;
    }

    for plan in change.create {
        batcher
            .execute(plan.create_sql.clone(), vec![])
            .await
            .map_err(batcher_err)?;
        batcher
            .execute(
                UPSERT_LEDGER.into(),
                vec![
                    plan.name.into_val(),
                    col_id.into_val(),
                    plan.kind.to_string().into_val(),
                    plan.fields.into_val(),
                ],
            )
            .await
            .map_err(batcher_err)?;
    }

    batcher
        .execute(
            "DELETE FROM _relation_fields WHERE collection_id = ?1".into(),
            vec![col_id.into_val()],
        )
        .await
        .map_err(batcher_err)?;
    for (rel_name, target_col_id) in change.relation_fields {
        batcher
            .execute(
                "INSERT OR REPLACE INTO _relation_fields (collection_id, rel_name, target_col_id) \
                 VALUES (?1, ?2, ?3)"
                    .into(),
                vec![
                    col_id.into_val(),
                    rel_name.into_val(),
                    target_col_id.into_val(),
                ],
            )
            .await
            .map_err(batcher_err)?;
    }

    Ok(())
}

/// Startup/backfill path: the server is not serving yet, so the raw connection
/// can plan and apply in one go without touching the write manager.
pub fn reconcile_indexes_sync(
    conn: &Connection,
    col_id: i64,
    schema: &CollectionSchema,
) -> IndexResult {
    let change = plan_index_changes(conn, col_id, schema)?;

    for name in change.drop_names {
        conn.execute(&format!("DROP INDEX IF EXISTS \"{}\"", name), [])?;
        conn.execute(
            "DELETE FROM _applied_indexes WHERE index_name = ?1",
            rusqlite::params![name],
        )?;
    }

    for plan in change.create {
        conn.execute_batch(&plan.create_sql)?;
        conn.execute(
            UPSERT_LEDGER,
            rusqlite::params![plan.name, col_id, plan.kind, plan.fields],
        )?;
    }

    conn.execute(
        "DELETE FROM _relation_fields WHERE collection_id = ?1",
        rusqlite::params![col_id],
    )?;
    for (rel_name, target_col_id) in change.relation_fields {
        conn.execute(
            "INSERT OR REPLACE INTO _relation_fields (collection_id, rel_name, target_col_id) \
             VALUES (?1, ?2, ?3)",
            rusqlite::params![col_id, rel_name, target_col_id],
        )?;
    }

    Ok(())
}
