//! Total-SQL uniqueness: schema-managed partial expression indexes on `records`
//! replace the old `_unique_values` side table. These tests drive the real
//! SQLite paths (indexes, the `_applied_indexes` ledger, the write manager).

mod common;

use apexkit_core::database::traits::{CollectionStore, Db, RecordStore};
use common::{fresh_db, parse_schema};
use rusqlite::Connection;
use serde_json::{Value, json};

const PUBLIC_POLICIES: &str = r#"{
    "read": "public", "create": "public", "update": "public", "delete": "public"
}"#;

fn schema_with(fields: Value, extra: &str) -> Value {
    let policies: Value = serde_json::from_str(PUBLIC_POLICIES).unwrap();
    let mut schema = json!({ "fields": fields, "policies": policies });
    if !extra.is_empty() {
        let extra: Value = serde_json::from_str(extra).unwrap();
        for (k, v) in extra.as_object().unwrap() {
            schema[k.as_str()] = v.clone();
        }
    }
    schema
}

fn unique_field_schema(field: &str, uid: &str) -> Value {
    let mut fields = serde_json::Map::new();
    fields.insert(
        field.to_string(),
        json!({ "type": "text", "required": false, "unique": true, "uid": uid }),
    );
    schema_with(Value::Object(fields), "")
}

fn data_conn(dir: &std::path::Path) -> Connection {
    Connection::open(dir.join("data.db")).unwrap()
}

fn ledger_names(conn: &Connection, col_id: i64) -> Vec<String> {
    let mut stmt = conn
        .prepare(
            "SELECT index_name FROM _applied_indexes WHERE collection_id = ?1 ORDER BY index_name",
        )
        .unwrap();
    let rows = stmt
        .query_map(rusqlite::params![col_id], |row| row.get::<_, String>(0))
        .unwrap();
    rows.map(|r| r.unwrap()).collect()
}

fn index_sql(conn: &Connection, name: &str) -> Option<String> {
    conn.query_row(
        "SELECT sql FROM sqlite_master WHERE type='index' AND name = ?1",
        rusqlite::params![name],
        |row| row.get::<_, Option<String>>(0),
    )
    .ok()
    .flatten()
}

#[tokio::test]
async fn unique_field_rejects_duplicate_within_a_collection_only() {
    let (dir, db) = fresh_db("sqlidx_unique").await;
    let col = db
        .create_collection(
            "products",
            &Some(parse_schema(unique_field_schema("sku", "uid_sku"))),
            None,
        )
        .await
        .unwrap();

    db.create_record(col, &json!({ "sku": "ABC" }))
        .await
        .unwrap();

    let err = db
        .create_record(col, &json!({ "sku": "ABC" }))
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("Unique constraint violation"),
        "expected a uniqueness error, got: {err}"
    );

    // A second collection must be free to reuse the same value: the index is
    // partial on `collection_id`.
    let col2 = db
        .create_collection(
            "products2",
            &Some(parse_schema(unique_field_schema("sku", "uid_sku"))),
            None,
        )
        .await
        .unwrap();
    db.create_record(col2, &json!({ "sku": "ABC" }))
        .await
        .unwrap();

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn missing_unique_values_do_not_conflict() {
    let (dir, db) = fresh_db("sqlidx_nulls").await;
    let col = db
        .create_collection(
            "items",
            &Some(parse_schema(unique_field_schema("sku", "uid_sku"))),
            None,
        )
        .await
        .unwrap();

    db.create_record(col, &json!({})).await.unwrap();
    db.create_record(col, &json!({})).await.unwrap();
    db.create_record(col, &json!({ "sku": null }))
        .await
        .unwrap();

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn failed_update_leaves_the_record_untouched() {
    let (dir, db) = fresh_db("sqlidx_update").await;
    let col = db
        .create_collection(
            "items",
            &Some(parse_schema(unique_field_schema("sku", "uid_sku"))),
            None,
        )
        .await
        .unwrap();

    db.create_record(col, &json!({ "sku": "A" })).await.unwrap();
    let b = db.create_record(col, &json!({ "sku": "B" })).await.unwrap();

    let err = db
        .update_record(col, b, &json!({ "sku": "A" }))
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("Unique constraint violation"),
        "expected a uniqueness error, got: {err}"
    );

    // The rejected UPDATE must not have been applied: the UNIQUE index rejects it
    // at the B-tree layer, so no compensating rollback is needed.
    let stored = db.get_record(col, b, None).await.unwrap().unwrap();
    assert_eq!(stored.data["sku"], json!("B"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn composite_unique_enforces_only_complete_tuples() {
    let (dir, db) = fresh_db("sqlidx_composite").await;
    let schema = schema_with(
        json!({
            "org": { "type": "text", "required": false, "uid": "uid_org" },
            "slug": { "type": "text", "required": false, "uid": "uid_slug" }
        }),
        r#"{ "composite_unique": [["org", "slug"]] }"#,
    );
    let col = db
        .create_collection("pages", &Some(parse_schema(schema)), None)
        .await
        .unwrap();

    db.create_record(col, &json!({ "org": "a", "slug": "x" }))
        .await
        .unwrap();
    let err = db
        .create_record(col, &json!({ "org": "a", "slug": "x" }))
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("Unique constraint violation"),
        "expected a uniqueness error, got: {err}"
    );

    // Different in either column is fine.
    db.create_record(col, &json!({ "org": "a", "slug": "y" }))
        .await
        .unwrap();
    db.create_record(col, &json!({ "org": "b", "slug": "x" }))
        .await
        .unwrap();

    // Incomplete tuples are outside the constraint.
    db.create_record(col, &json!({ "org": "a" })).await.unwrap();
    db.create_record(col, &json!({ "org": "a" })).await.unwrap();

    let conn = data_conn(&dir);
    let names = ledger_names(&conn, col);
    assert_eq!(names.len(), 1, "one composite index expected: {names:?}");
    assert!(names[0].starts_with(&format!("idx_c_{col}_")), "{names:?}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn relation_of_type_one_is_unique() {
    let (dir, db) = fresh_db("sqlidx_rel_unique").await;
    let author_col = db
        .create_collection(
            "authors",
            &Some(parse_schema(schema_with(
                json!({ "name": { "type": "text", "required": false, "uid": "uid_name" } }),
                "",
            ))),
            None,
        )
        .await
        .unwrap();

    let schema = schema_with(
        json!({ "title": { "type": "text", "required": false, "uid": "uid_title" } }),
        r#"{ "relations": { "author": {
            "target_collection": "authors",
            "relation_type": "one",
            "uid": "uid_author"
        } } }"#,
    );
    let col = db
        .create_collection("books", &Some(parse_schema(schema)), None)
        .await
        .unwrap();

    let author = db
        .create_record(author_col, &json!({ "name": "Ada" }))
        .await
        .unwrap();

    db.create_record(col, &json!({ "title": "One", "author": author }))
        .await
        .unwrap();
    let err = db
        .create_record(col, &json!({ "title": "Two", "author": author }))
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("Unique constraint violation"),
        "expected a uniqueness error, got: {err}"
    );

    let conn = data_conn(&dir);
    let names = ledger_names(&conn, col);
    assert_eq!(names.len(), 1, "one relation index expected: {names:?}");
    assert!(names[0].starts_with(&format!("idx_ru_{col}_")), "{names:?}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn renaming_a_unique_field_rebuilds_its_index() {
    let (dir, db) = fresh_db("sqlidx_rename").await;
    let col = db
        .create_collection(
            "items",
            &Some(parse_schema(unique_field_schema("sku", "uid_fixed"))),
            None,
        )
        .await
        .unwrap();
    let rec = db.create_record(col, &json!({ "sku": "X" })).await.unwrap();

    // Same uid, new name: the index keeps its name, so only the ledger's field
    // list reveals that the expression must be rebuilt.
    let renamed = schema_with(
        json!({ "code": { "type": "text", "required": false, "unique": true, "uid": "uid_fixed" } }),
        "",
    );
    db.update_collection(col, None, Some(parse_schema(renamed)))
        .await
        .unwrap();

    let stored = db.get_record(col, rec, None).await.unwrap().unwrap();
    assert_eq!(stored.data["code"], json!("X"));
    assert!(stored.data.get("sku").is_none());

    let conn = data_conn(&dir);
    let name = format!("idx_u_{col}_uid_fixed");
    let sql = index_sql(&conn, &name).expect("index should still exist");
    assert!(
        sql.contains("$.code"),
        "index expression should follow the rename: {sql}"
    );
    assert!(!sql.contains("$.sku"), "stale field in index: {sql}");

    // And the rebuilt index still enforces the constraint.
    let err = db
        .create_record(col, &json!({ "code": "X" }))
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("Unique constraint violation"),
        "expected a uniqueness error, got: {err}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn deleting_a_collection_drops_its_indexes_and_ledger_rows() {
    let (dir, db) = fresh_db("sqlidx_delete").await;
    let col = db
        .create_collection(
            "items",
            &Some(parse_schema(unique_field_schema("sku", "uid_sku"))),
            None,
        )
        .await
        .unwrap();

    let conn = data_conn(&dir);
    let name = format!("idx_u_{col}_uid_sku");
    assert!(
        index_sql(&conn, &name).is_some(),
        "index should exist first"
    );

    db.delete_collection(col).await.unwrap();

    assert!(
        index_sql(&conn, &name).is_none(),
        "index must be dropped with the collection"
    );
    assert!(ledger_names(&conn, col).is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn legacy_unique_values_table_is_gone() {
    let (dir, _db) = fresh_db("sqlidx_legacy").await;
    let conn = data_conn(&dir);
    let tables: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='_unique_values'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(tables, 0, "the _unique_values side table must be dropped");

    let _ = std::fs::remove_dir_all(&dir);
}
