//! Relation rows are derived in SQLite: triggers on `records` write `_relations`
//! from the JSONB payload, and deleting a record or a collection cascades in the
//! database instead of in Rust.

mod common;

use apexkit_core::database::traits::{CollectionStore, RecordStore, RelationStore};
use common::{fresh_db, parse_schema};
use rusqlite::Connection;
use serde_json::{Value, json};

const PUBLIC_POLICIES: &str = r#"{
    "read": "public", "create": "public", "update": "public", "delete": "public"
}"#;

fn text_field(uid: &str) -> Value {
    json!({ "type": "text", "required": false, "uid": uid })
}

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

fn books_schema() -> Value {
    schema_with(
        json!({ "title": text_field("uid_title") }),
        r#"{ "relations": { "author": {
            "target_collection": "authors",
            "relation_type": "many",
            "uid": "uid_author"
        } } }"#,
    )
}

fn data_conn(dir: &std::path::Path) -> Connection {
    Connection::open(dir.join("data.db")).unwrap()
}

/// `(rel_name, target_col_id, target_rec_id)` for one origin record.
fn relations_of(conn: &Connection, col_id: i64, rec_id: i64) -> Vec<(String, i64, i64)> {
    let mut stmt = conn
        .prepare(
            "SELECT rel_name, target_col_id, target_rec_id FROM _relations \
             WHERE origin_col_id = ?1 AND origin_rec_id = ?2 ORDER BY rel_name, target_rec_id",
        )
        .unwrap();
    let rows = stmt
        .query_map(rusqlite::params![col_id, rec_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .unwrap();
    rows.map(|r| r.unwrap()).collect()
}

fn count(conn: &Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |row| row.get(0)).unwrap()
}

async fn two_collections(
    db: &std::sync::Arc<dyn apexkit_core::database::traits::Db>,
) -> (i64, i64) {
    let authors = db
        .create_collection(
            "authors",
            &Some(parse_schema(schema_with(
                json!({ "name": text_field("uid_name") }),
                "",
            ))),
            None,
        )
        .await
        .unwrap();
    let books = db
        .create_collection("books", &Some(parse_schema(books_schema())), None)
        .await
        .unwrap();
    (books, authors)
}

#[tokio::test]
async fn record_writes_maintain_relation_rows() {
    let (dir, db) = fresh_db("reltrigger").await;
    let (books, authors) = two_collections(&db).await;

    let ada = db
        .create_record(authors, &json!({ "name": "Ada" }))
        .await
        .unwrap();
    let grace = db
        .create_record(authors, &json!({ "name": "Grace" }))
        .await
        .unwrap();

    let book = db
        .create_record(books, &json!({ "title": "B", "author": ada }))
        .await
        .unwrap();

    let conn = data_conn(&dir);
    assert_eq!(
        relations_of(&conn, books, book),
        vec![("author".to_string(), authors, ada)]
    );

    // An update rewrites the derived row instead of appending to it.
    db.update_record(books, book, &json!({ "author": grace }))
        .await
        .unwrap();
    assert_eq!(
        relations_of(&conn, books, book),
        vec![("author".to_string(), authors, grace)]
    );

    // Updates merge into the stored payload, so omitting the field keeps the
    // link: only an explicit null (or 0) clears it.
    db.update_record(books, book, &json!({ "title": "B" }))
        .await
        .unwrap();
    assert_eq!(
        relations_of(&conn, books, book),
        vec![("author".to_string(), authors, grace)]
    );

    db.update_record(books, book, &json!({ "author": null }))
        .await
        .unwrap();
    assert!(relations_of(&conn, books, book).is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn string_relation_ids_are_coerced_and_zero_is_ignored() {
    let (dir, db) = fresh_db("relcoerce").await;
    let (books, authors) = two_collections(&db).await;
    let ada = db
        .create_record(authors, &json!({ "name": "Ada" }))
        .await
        .unwrap();
    let book = db
        .create_record(books, &json!({ "title": "B" }))
        .await
        .unwrap();

    let conn = data_conn(&dir);

    db.update_record(books, book, &json!({ "author": ada.to_string() }))
        .await
        .unwrap();
    assert_eq!(
        relations_of(&conn, books, book),
        vec![("author".to_string(), authors, ada)],
        "a numeric string must resolve to the same row as the integer"
    );

    db.update_record(books, book, &json!({ "author": 0 }))
        .await
        .unwrap();
    assert!(
        relations_of(&conn, books, book).is_empty(),
        "0 is the old sentinel for 'no relation' and must not create a row"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn deleting_a_record_removes_both_sides_of_its_links() {
    let (dir, db) = fresh_db("relcascade").await;
    let (books, authors) = two_collections(&db).await;

    let ada = db
        .create_record(authors, &json!({ "name": "Ada" }))
        .await
        .unwrap();
    let book = db
        .create_record(books, &json!({ "title": "B", "author": ada }))
        .await
        .unwrap();

    let conn = data_conn(&dir);
    assert_eq!(relations_of(&conn, books, book).len(), 1);

    // Deleting the target removes the link that pointed at it.
    db.delete_record(authors, ada).await.unwrap();
    assert!(relations_of(&conn, books, book).is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn deleting_a_collection_cascades_records_relations_and_field_map() {
    let (dir, db) = fresh_db("relcollcascade").await;
    let (books, authors) = two_collections(&db).await;
    let ada = db
        .create_record(authors, &json!({ "name": "Ada" }))
        .await
        .unwrap();
    db.create_record(books, &json!({ "title": "B", "author": ada }))
        .await
        .unwrap();

    let conn = data_conn(&dir);
    assert_eq!(
        count(
            &conn,
            &format!("SELECT COUNT(*) FROM records WHERE collection_id = {books}")
        ),
        1
    );

    db.delete_collection(books).await.unwrap();

    assert_eq!(
        count(
            &conn,
            &format!("SELECT COUNT(*) FROM records WHERE collection_id = {books}")
        ),
        0,
        "records must be gone"
    );
    assert_eq!(
        count(
            &conn,
            &format!(
                "SELECT COUNT(*) FROM _relations WHERE origin_col_id = {books} OR target_col_id = {books}"
            )
        ),
        0,
        "relation rows must be gone"
    );
    assert_eq!(
        count(
            &conn,
            &format!("SELECT COUNT(*) FROM _relation_fields WHERE collection_id = {books}")
        ),
        0,
        "the relation-field map must be gone"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn relation_field_map_tracks_schema_changes() {
    let (dir, db) = fresh_db("relfieldmap").await;
    let (books, authors) = two_collections(&db).await;

    let conn = data_conn(&dir);
    let mapped: Vec<(String, i64)> = {
        let mut stmt = conn
            .prepare(
                "SELECT rel_name, target_col_id FROM _relation_fields WHERE collection_id = ?1",
            )
            .unwrap();
        let rows = stmt
            .query_map(rusqlite::params![books], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap();
        rows.map(|r| r.unwrap()).collect()
    };
    assert_eq!(mapped, vec![("author".to_string(), authors)]);

    // Dropping the relation from the schema clears the trigger's map, so later
    // writes stop producing rows for it.
    db.update_collection(
        books,
        None,
        Some(parse_schema(schema_with(
            json!({ "title": text_field("uid_title") }),
            "",
        ))),
    )
    .await
    .unwrap();

    assert_eq!(
        count(
            &conn,
            &format!("SELECT COUNT(*) FROM _relation_fields WHERE collection_id = {books}")
        ),
        0
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn explicit_relation_api_still_works() {
    let (dir, db) = fresh_db("relapi").await;
    let (books, authors) = two_collections(&db).await;
    let ada = db
        .create_record(authors, &json!({ "name": "Ada" }))
        .await
        .unwrap();
    let book = db
        .create_record(books, &json!({ "title": "B" }))
        .await
        .unwrap();

    db.create_relation(books, book, authors, ada, "author")
        .await
        .unwrap();

    let conn = data_conn(&dir);
    assert_eq!(
        relations_of(&conn, books, book),
        vec![("author".to_string(), authors, ada)]
    );

    db.delete_relation(books, book, authors, ada, "author")
        .await
        .unwrap();
    assert!(relations_of(&conn, books, book).is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

fn relation_columns(conn: &Connection) -> Vec<String> {
    let mut stmt = conn.prepare("PRAGMA table_info(_relations)").unwrap();
    let rows = stmt.query_map([], |row| row.get::<_, String>(1)).unwrap();
    rows.map(|r| r.unwrap()).collect()
}

#[tokio::test]
async fn boot_rebuilds_a_legacy_relations_table_and_keeps_its_rows() {
    let dir = common::temp_dir("rellegacy");
    let (_core, data, _log, _sys, _vec) = common::open_databases(&dir);

    data.execute_batch(
        "DROP TABLE _relations;
         CREATE TABLE _relations (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             origin_col_id INTEGER NOT NULL,
             origin_rec_id INTEGER NOT NULL,
             target_col_id INTEGER NOT NULL,
             target_rec_id INTEGER NOT NULL,
             rel_name TEXT NOT NULL,
             properties JSON
         );
         CREATE UNIQUE INDEX idx_relations_unique ON _relations
             (origin_col_id, origin_rec_id, target_col_id, target_rec_id, rel_name);
         INSERT INTO _relations (origin_col_id, origin_rec_id, target_col_id, target_rec_id, rel_name)
             VALUES (1, 2, 3, 4, 'author');",
    )
    .unwrap();

    apexkit_core::database::sqlite::setup::setup_data(&data).unwrap();

    assert_eq!(
        relation_columns(&data),
        vec![
            "origin_col_id",
            "origin_rec_id",
            "rel_name",
            "target_col_id",
            "target_rec_id"
        ],
        "the lean shape has no id/properties"
    );
    assert_eq!(
        count(&data, "SELECT COUNT(*) FROM _relations"),
        1,
        "existing links must survive the rebuild"
    );

    // Idempotent: a second boot leaves the migrated table alone.
    apexkit_core::database::sqlite::setup::setup_data(&data).unwrap();
    assert_eq!(count(&data, "SELECT COUNT(*) FROM _relations"), 1);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn relations_table_has_the_lean_shape() {
    let (dir, _db) = fresh_db("relshape").await;
    let conn = data_conn(&dir);

    assert_eq!(
        relation_columns(&conn),
        vec![
            "origin_col_id",
            "origin_rec_id",
            "rel_name",
            "target_col_id",
            "target_rec_id"
        ]
    );

    let _ = std::fs::remove_dir_all(&dir);
}
