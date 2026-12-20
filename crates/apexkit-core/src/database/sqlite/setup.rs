use crate::database::models::schema::CollectionSchema;
use crate::database::traits::VectorProvider;
use crate::models::ChangesetEvent;
use crate::search::SearchManager;
use rusqlite::{Connection, Result};
use std::sync::Arc;

pub async fn a_new_database_connection(
    vector_provider: Arc<dyn VectorProvider>,
    forwarder: Option<Arc<dyn crate::batching::WriteForwarder>>,
    event_tx: Option<tokio::sync::broadcast::Sender<ChangesetEvent>>,
) -> std::result::Result<super::connections::ApexKit, Box<dyn std::error::Error + Send + Sync>> {
    let base_path = "storage/system";
    let base_dirs = vec![
        base_path,
        "storage/system/uploads",
        "storage/system/indexes",
        "storage/tenants",
        "storage/sandboxes",
        "storage/tmp",
    ];

    for dir in base_dirs {
        std::fs::create_dir_all(dir)
            .map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)?;
    }

    let core = Connection::open(format!("{}/core.db", base_path))?;
    let data = Connection::open(format!("{}/data.db", base_path))?;
    let log = Connection::open(format!("{}/logs.db", base_path))?;
    let sys = Connection::open(format!("{}/system.db", base_path))?;
    let vec = Connection::open(format!("{}/vectors.db", base_path))?;

    apply_pragmas(&core)?;
    apply_pragmas(&data)?;
    apply_pragmas(&log)?;
    apply_pragmas(&sys)?;
    apply_pragmas(&vec)?;

    setup_core(&core)?;
    setup_data(&data)?;
    setup_logs(&log)?;
    setup_sys(&sys)?;
    setup_vectors(&vec)?;

    let mut instance = super::connections::ApexKit::new(
        base_path,
        core,
        data,
        log,
        sys,
        vec,
        vector_provider,
        forwarder,
        event_tx,
        "root".to_string(),
    );

    instance
        .get_core_read()
        .await
        .execute_batch("PRAGMA busy_timeout = 5000;")?;
    instance
        .get_data_read()
        .await
        .execute_batch("PRAGMA busy_timeout = 5000;")?;
    instance
        .get_log_read()
        .await
        .execute_batch("PRAGMA busy_timeout = 5000;")?;
    instance
        .get_sys_read()
        .await
        .execute_batch("PRAGMA busy_timeout = 5000;")?;
    instance
        .get_vector_read()
        .await
        .execute_batch("PRAGMA busy_timeout = 5000;")?;

    instance.set_search_manager(Arc::new(SearchManager::new("storage/system/indexes")));

    Ok(instance)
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

pub fn apply_pragmas(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "
        PRAGMA journal_mode = WAL;
        PRAGMA synchronous = NORMAL;
        PRAGMA busy_timeout = 5000;
        PRAGMA temp_store = MEMORY;
        PRAGMA cache_size = -64000;
        PRAGMA wal_autocheckpoint = 1000;
        PRAGMA mmap_size = 30000000000;
    ",
    )?;
    Ok(())
}

pub fn setup_core(conn: &Connection) -> Result<()> {
    conn.execute("CREATE TABLE IF NOT EXISTS users (id INTEGER PRIMARY KEY AUTOINCREMENT, email TEXT NOT NULL UNIQUE, password_hash TEXT NOT NULL, role TEXT NOT NULL, is_verified BOOLEAN DEFAULT 0, metadata JSON DEFAULT '{}')", [])?;
    let _ = conn.execute(
        "ALTER TABLE users ADD COLUMN metadata JSON DEFAULT '{}'",
        [],
    );

    conn.execute("CREATE TABLE IF NOT EXISTS auth_identities (id INTEGER PRIMARY KEY AUTOINCREMENT, user_id INTEGER NOT NULL, provider TEXT NOT NULL, provider_id TEXT NOT NULL)", [])?;
    conn.execute("CREATE TABLE IF NOT EXISTS auth_tokens (token TEXT PRIMARY KEY, user_id INTEGER NOT NULL, type TEXT NOT NULL, expires_at DATETIME NOT NULL)", [])?;
    conn.execute("CREATE TABLE IF NOT EXISTS _system_config_settings (key TEXT PRIMARY KEY, value TEXT NOT NULL, encrypted BOOLEAN DEFAULT 0, updated_at DATETIME DEFAULT CURRENT_TIMESTAMP)", [])?;
    let _ = conn.execute("DROP TABLE IF EXISTS _api_keys", []); // Clean transition
    conn.execute(
        "CREATE TABLE IF NOT EXISTS _api_keys_v2 (
        id INTEGER PRIMARY KEY AUTOINCREMENT, 
        name TEXT NOT NULL, 
        tenant_id TEXT NOT NULL, 
        key_id TEXT NOT NULL, 
        secret_hash TEXT NOT NULL, 
        issuer TEXT NOT NULL,
        env_type TEXT NOT NULL,
        roles JSON DEFAULT '[]', 
        status TEXT DEFAULT 'active', 
        bypass_cors BOOLEAN DEFAULT 0,
        created_at DATETIME DEFAULT CURRENT_TIMESTAMP
    )",
        [],
    )?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_api_keys_lookup ON _api_keys_v2(tenant_id, key_id)",
        [],
    )?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS _tenants (
        id TEXT PRIMARY KEY,
        name TEXT,
        owner_id INTEGER,
        status TEXT DEFAULT 'active',
        tier TEXT DEFAULT 'free',
        max_storage_mb INTEGER DEFAULT 500,
        current_storage_mb REAL DEFAULT 0,
        max_vectors INTEGER DEFAULT 10000,
        current_vectors INTEGER DEFAULT 0,
        max_ai_requests INTEGER DEFAULT 100,
        current_ai_requests INTEGER DEFAULT 0,
        max_sse INTEGER DEFAULT 500,
        max_ws INTEGER DEFAULT 300,
        created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
        updated_at DATETIME DEFAULT CURRENT_TIMESTAMP
    )",
        [],
    )?;

    let _ = conn.execute(
        "ALTER TABLE _tenants ADD COLUMN max_sse INTEGER DEFAULT 500",
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE _tenants ADD COLUMN max_ws INTEGER DEFAULT 300",
        [],
    );

    conn.execute(
        "CREATE TABLE IF NOT EXISTS _sandboxes (
        id TEXT PRIMARY KEY,
        name TEXT,
        owner_id INTEGER,
        status TEXT DEFAULT 'active',
        max_storage_mb INTEGER DEFAULT 100,
        current_storage_mb REAL DEFAULT 0,
        expires_at DATETIME,
        created_at DATETIME DEFAULT CURRENT_TIMESTAMP
    )",
        [],
    )?;
    // [NEW] Apply schema modifications safely
    let _ = conn.execute(
        "ALTER TABLE _sandboxes ADD COLUMN scope TEXT DEFAULT 'root'",
        [],
    );
    let _ = conn.execute("ALTER TABLE _sandboxes ADD COLUMN tenant_id TEXT", []);
    let _ = conn.execute(
        "ALTER TABLE _sandboxes ADD COLUMN max_vectors INTEGER DEFAULT 10000",
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE _sandboxes ADD COLUMN current_vectors INTEGER DEFAULT 0",
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE _sandboxes ADD COLUMN max_ai_requests INTEGER DEFAULT 100",
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE _sandboxes ADD COLUMN current_ai_requests INTEGER DEFAULT 0",
        [],
    );

    Ok(())
}

/// The data model uses `_`-prefixed names for everything the engine reserves:
/// the `_records` / `_collections` tables and their `_id`, `_collection_id`,
/// `_data`, `_created`, `_updated`, `_name`, `_schema`, `_index_key` columns.
/// A user field called `id` or `data` therefore no longer shares a name with a
/// system column.
///
/// Databases created before the rename keep their rows: the tables and columns
/// are renamed in place, and SQLite rewrites the triggers, indexes and partial
/// index predicates that mention them.
fn migrate_legacy_data_names(conn: &Connection) -> Result<()> {
    rename_table_and_columns(
        conn,
        "records",
        "_records",
        &[
            ("id", "_id"),
            ("collection_id", "_collection_id"),
            ("data", "_data"),
            ("created", "_created"),
            ("updated", "_updated"),
        ],
    )?;
    rename_table_and_columns(
        conn,
        "collections",
        "_collections",
        &[
            ("id", "_id"),
            ("name", "_name"),
            ("schema", "_schema"),
            ("index_key", "_index_key"),
        ],
    )?;
    Ok(())
}

fn rename_table_and_columns(
    conn: &Connection,
    old_table: &str,
    new_table: &str,
    columns: &[(&str, &str)],
) -> Result<()> {
    if table_exists(conn, old_table)? && !table_exists(conn, new_table)? {
        conn.execute(
            &format!("ALTER TABLE \"{old_table}\" RENAME TO \"{new_table}\""),
            [],
        )?;
    }
    if !table_exists(conn, new_table)? {
        return Ok(());
    }
    for (old, new) in columns {
        if column_exists(conn, new_table, old)? && !column_exists(conn, new_table, new)? {
            conn.execute(
                &format!("ALTER TABLE \"{new_table}\" RENAME COLUMN \"{old}\" TO \"{new}\""),
                [],
            )?;
        }
    }
    Ok(())
}

fn table_exists(conn: &Connection, name: &str) -> Result<bool> {
    let mut stmt =
        conn.prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1")?;
    stmt.exists(rusqlite::params![name])
}

fn column_exists(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info(\"{table}\")"))?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        if row.get::<_, String>(1)? == column {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn setup_data(conn: &Connection) -> Result<()> {
    // Triggers pin the old table and column names, so they go first: the rename
    // below then has no schema object left to re-parse, and they are rebuilt
    // against the new names at the end of this function.
    drop_relation_triggers(conn)?;
    migrate_legacy_data_names(conn)?;

    conn.execute("CREATE TABLE IF NOT EXISTS _collections (_id INTEGER PRIMARY KEY AUTOINCREMENT, _name TEXT NOT NULL, _schema JSON, _index_key TEXT UNIQUE)", [])?;
    let _ = conn.execute("ALTER TABLE _collections ADD COLUMN _index_key TEXT", []);

    conn.execute("CREATE TABLE IF NOT EXISTS _records (_id INTEGER PRIMARY KEY AUTOINCREMENT, _collection_id INTEGER NOT NULL, _data JSONB NOT NULL, _created DATETIME DEFAULT CURRENT_TIMESTAMP, _updated DATETIME DEFAULT CURRENT_TIMESTAMP)", [])?;

    let _ = conn.execute(
        "ALTER TABLE _records ADD COLUMN _created DATETIME DEFAULT CURRENT_TIMESTAMP",
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE _records ADD COLUMN _updated DATETIME DEFAULT CURRENT_TIMESTAMP",
        [],
    );

    // [CRITICAL PERFORMANCE FIX]: Index on collection_id to prevent Full Table Scans on EVERY API list/query call.
    let _ = conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_records_collection ON _records(_collection_id, _id DESC)",
        [],
    );

    conn.execute("CREATE TABLE IF NOT EXISTS _storage_files (id INTEGER PRIMARY KEY AUTOINCREMENT, filename TEXT NOT NULL, original_name TEXT NOT NULL, mime_type TEXT NOT NULL, size INTEGER NOT NULL, user_id INTEGER, created_at DATETIME DEFAULT CURRENT_TIMESTAMP)", [])?;

    migrate_relations_table(conn)?;
    // Which relation fields a collection has, and where they point. Triggers need
    // this as data: a trigger cannot read the collection's JSON schema.
    conn.execute("CREATE TABLE IF NOT EXISTS _relation_fields (collection_id INTEGER NOT NULL, rel_name TEXT NOT NULL, target_col_id INTEGER NOT NULL, PRIMARY KEY (collection_id, rel_name))", [])?;
    conn.execute("CREATE INDEX IF NOT EXISTS idx_relations_target ON _relations(target_col_id, target_rec_id, rel_name)", [])?;
    install_relation_triggers(conn)?;

    // Uniqueness is enforced by SQLite partial expression indexes on `_records`
    // (see `reconcile_indexes_sync`); the old side table is gone.
    conn.execute("DROP TABLE IF EXISTS _unique_values", [])?;

    // Ledger of the schema-managed indexes that actually exist, so a rename or a
    // dropped constraint can find and remove its index again.
    conn.execute(
        "CREATE TABLE IF NOT EXISTS _applied_indexes (
            index_name    TEXT PRIMARY KEY,
            collection_id INTEGER NOT NULL,
            kind          TEXT NOT NULL,
            fields        TEXT NOT NULL
        )",
        [],
    )?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_applied_indexes_collection ON _applied_indexes(collection_id)",
        [],
    )?;

    backfill_collection_indexes(conn)?;
    Ok(())
}

/// Rebuild `_relations` in its lean shape: no surrogate `id`, no unused
/// `properties`, and the natural key as PRIMARY KEY so a duplicate link is
/// impossible without a second index.
fn migrate_relations_table(conn: &Connection) -> Result<()> {
    let mut columns: Vec<String> = Vec::new();
    {
        let mut stmt = conn.prepare("PRAGMA table_info(_relations)")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            columns.push(row.get::<_, String>(1)?);
        }
    }

    if !columns.is_empty() && !columns.iter().any(|c| c == "id" || c == "properties") {
        return Ok(());
    }

    // Renaming a table re-parses every trigger in the schema, and the relation
    // triggers reference `_relations`, which is absent mid-rebuild.
    drop_relation_triggers(conn)?;

    let copy = if columns.is_empty() {
        ""
    } else {
        "INSERT OR IGNORE INTO _relations_new (origin_col_id, origin_rec_id, rel_name, target_col_id, target_rec_id)
           SELECT origin_col_id, origin_rec_id, rel_name, target_col_id, target_rec_id FROM _relations;
         DROP TABLE _relations;"
    };

    conn.execute_batch(&format!(
        "BEGIN;
         CREATE TABLE IF NOT EXISTS _relations_new (
             origin_col_id INTEGER NOT NULL,
             origin_rec_id INTEGER NOT NULL,
             rel_name      TEXT    NOT NULL,
             target_col_id INTEGER NOT NULL,
             target_rec_id INTEGER NOT NULL,
             PRIMARY KEY (origin_col_id, origin_rec_id, rel_name, target_rec_id)
         );
         {copy}
         ALTER TABLE _relations_new RENAME TO _relations;
         COMMIT;"
    ))?;
    Ok(())
}

/// Keep `_relations` and collection deletes in step with `records`, in SQL.
///
/// The triggers read the relation targets from `_relation_fields` rather than
/// from the collection schema, so they stay correct for any schema shape. Array
/// valued relation fields are not expanded: validation rejects them.
fn drop_relation_triggers(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "DROP TRIGGER IF EXISTS trg_relations_on_insert;
         DROP TRIGGER IF EXISTS trg_relations_on_update;
         DROP TRIGGER IF EXISTS trg_relations_on_delete;
         DROP TRIGGER IF EXISTS trg_collection_cascade;",
    )?;
    Ok(())
}

fn install_relation_triggers(conn: &Connection) -> Result<()> {
    drop_relation_triggers(conn)?;
    conn.execute_batch(
        "CREATE TRIGGER trg_relations_on_insert AFTER INSERT ON _records
         BEGIN
             INSERT OR IGNORE INTO _relations
                 (origin_col_id, origin_rec_id, rel_name, target_col_id, target_rec_id)
             SELECT rf.collection_id, NEW._id, rf.rel_name, rf.target_col_id,
                    CAST(json_extract(NEW._data, '$.' || rf.rel_name) AS INTEGER)
               FROM _relation_fields rf
              WHERE rf.collection_id = NEW._collection_id
                AND json_type(NEW._data, '$.' || rf.rel_name) IS NOT NULL
                AND CAST(json_extract(NEW._data, '$.' || rf.rel_name) AS INTEGER) <> 0;
         END;

         CREATE TRIGGER trg_relations_on_update AFTER UPDATE OF _data ON _records
         BEGIN
             DELETE FROM _relations
              WHERE origin_col_id = OLD._collection_id AND origin_rec_id = OLD._id;
             INSERT OR IGNORE INTO _relations
                 (origin_col_id, origin_rec_id, rel_name, target_col_id, target_rec_id)
             SELECT rf.collection_id, NEW._id, rf.rel_name, rf.target_col_id,
                    CAST(json_extract(NEW._data, '$.' || rf.rel_name) AS INTEGER)
               FROM _relation_fields rf
              WHERE rf.collection_id = NEW._collection_id
                AND json_type(NEW._data, '$.' || rf.rel_name) IS NOT NULL
                AND CAST(json_extract(NEW._data, '$.' || rf.rel_name) AS INTEGER) <> 0;
         END;

         CREATE TRIGGER trg_relations_on_delete AFTER DELETE ON _records
         BEGIN
             DELETE FROM _relations
              WHERE origin_col_id = OLD._collection_id AND origin_rec_id = OLD._id;
             DELETE FROM _relations
              WHERE target_col_id = OLD._collection_id AND target_rec_id = OLD._id;
         END;

         CREATE TRIGGER trg_collection_cascade AFTER DELETE ON _collections
         BEGIN
             DELETE FROM _relation_fields WHERE collection_id = OLD._id;
             DELETE FROM _relations
              WHERE origin_col_id = OLD._id OR target_col_id = OLD._id;
             DELETE FROM _records WHERE _collection_id = OLD._id;
         END;",
    )?;
    Ok(())
}

/// Build the indexes each existing collection's schema asks for.
///
/// Runs on every boot, but `reconcile_indexes_sync` skips collections whose
/// ledger already matches the schema, so the steady-state cost is one query per
/// collection. Failures are logged, never fatal: a collection whose data already
/// violates a new UNIQUE constraint must not stop the server from booting.
fn backfill_collection_indexes(conn: &Connection) -> Result<()> {
    let mut collections: Vec<(i64, Option<String>)> = Vec::new();
    {
        let mut stmt = conn.prepare("SELECT _id, _schema FROM _collections")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            collections.push((row.get(0)?, row.get(1)?));
        }
    }

    for (col_id, schema_json) in collections {
        let Some(schema_json) = schema_json else {
            continue;
        };
        let Ok(schema) = serde_json::from_str::<CollectionSchema>(&schema_json) else {
            continue;
        };
        if let Err(e) = super::utils::reconcile_indexes_sync(conn, col_id, &schema) {
            tracing::warn!(
                "Could not reconcile SQL indexes for collection {}: {}",
                col_id,
                e
            );
        }
    }
    Ok(())
}

pub fn setup_logs(conn: &Connection) -> Result<()> {
    conn.execute("CREATE TABLE IF NOT EXISTS _audit_logs (id INTEGER PRIMARY KEY AUTOINCREMENT, level TEXT NOT NULL, message TEXT NOT NULL, source TEXT NOT NULL, meta JSON, timestamp DATETIME DEFAULT CURRENT_TIMESTAMP)", [])?;
    conn.execute(
        "CREATE TABLE IF NOT EXISTS _system_logs (
        id INTEGER PRIMARY KEY AUTOINCREMENT, 
        level TEXT NOT NULL, 
        target TEXT NOT NULL, 
        message TEXT NOT NULL, 
        timestamp DATETIME DEFAULT CURRENT_TIMESTAMP
    )",
        [],
    )?;
    Ok(())
}

pub fn setup_sys(conn: &Connection) -> Result<()> {
    conn.execute("CREATE TABLE IF NOT EXISTS _ai_actions (id INTEGER PRIMARY KEY AUTOINCREMENT, slug TEXT UNIQUE NOT NULL, name TEXT NOT NULL, model TEXT NOT NULL, system_prompt TEXT, template TEXT NOT NULL, config JSON, created_at DATETIME DEFAULT CURRENT_TIMESTAMP)", [])?;
    conn.execute("CREATE TABLE IF NOT EXISTS _ai_sessions (id TEXT PRIMARY KEY, name TEXT NOT NULL, messages JSON, current_manifest JSON, pending_manifest JSON, diff_summary TEXT, last_error TEXT, created_at DATETIME DEFAULT CURRENT_TIMESTAMP)", [])?;
    conn.execute("CREATE TABLE IF NOT EXISTS _plugins (id TEXT PRIMARY KEY, name TEXT NOT NULL, version TEXT NOT NULL, manifest JSON NOT NULL, description TEXT, created_at DATETIME DEFAULT CURRENT_TIMESTAMP)", [])?;
    conn.execute("CREATE TABLE IF NOT EXISTS _templates (id INTEGER PRIMARY KEY AUTOINCREMENT, slug TEXT UNIQUE NOT NULL, content TEXT NOT NULL, script_id INTEGER, created_at DATETIME DEFAULT CURRENT_TIMESTAMP)", [])?;
    conn.execute("CREATE TABLE IF NOT EXISTS _scripts (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT UNIQUE NOT NULL, trigger_type TEXT NOT NULL, code TEXT NOT NULL, active BOOLEAN DEFAULT 1, target_collection TEXT, visibility TEXT DEFAULT 'private', metadata JSON DEFAULT '{}', created_at DATETIME DEFAULT CURRENT_TIMESTAMP)", [])?;
    conn.execute(
        "CREATE TABLE IF NOT EXISTS _replicas (
        id TEXT PRIMARY KEY,
        scopes TEXT NOT NULL,
        last_seen DATETIME DEFAULT CURRENT_TIMESTAMP
    )",
        [],
    )?;

    let _ = conn.execute(
        "ALTER TABLE _scripts ADD COLUMN visibility TEXT DEFAULT 'private'",
        [],
    );
    let _ = conn.execute("ALTER TABLE _scripts ADD COLUMN metadata JSON", []);
    Ok(())
}

pub fn setup_vectors(conn: &Connection) -> Result<()> {
    conn.execute(
        "CREATE TABLE IF NOT EXISTS vectors (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            collection_id INTEGER NOT NULL,
            record_id INTEGER NOT NULL,
            field_name TEXT NOT NULL,
            vector BLOB NOT NULL,
            model TEXT NOT NULL DEFAULT 'unknown',
            created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
            UNIQUE(collection_id, record_id, field_name, model) 
        )",
        [],
    )?;
    let _ = conn.execute("CREATE UNIQUE INDEX IF NOT EXISTS idx_vec_unique_model ON vectors(collection_id, record_id, field_name, model)", []);
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_vec_record ON vectors(record_id)",
        [],
    )?;
    Ok(())
}
