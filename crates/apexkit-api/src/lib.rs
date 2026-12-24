pub mod api;
pub mod backup;
pub mod context;
pub mod docs_embed;
pub mod dto;
pub mod graphql;
pub mod hooks;
pub mod replication;
pub mod server;
pub mod state;
pub mod system;
pub mod utils;
pub mod workspaces_manager;

pub use api::storage;
pub use context::{GlobalJobContext, ScopedScriptContext};
pub use dto::{
    AppError, AuthRequest, AuthResponse, CollectionResponse, CreateCollectionReq, IdPath,
    ProblemDetail, RecordListResponse, RecordPath, RecordResponse, RelationRequest, SearchQuery,
    UpdateCollection, UserDto,
};
pub use server::router::ApiDoc;
pub use state::{AppState, DynRateLimiter};
use std::net::SocketAddr;
pub use utils::{BaseUrl, DatabaseConnection, StorageConnection};

use apexkit_core::{
    Db, VectorProvider,
    cache::CachedDb,
    database::{
        sqlite::connections::a_new_database_connection,
        traits::{CollectionStore, RecordStore, SearchStore, VectorStore},
    },
    models::{
        ChangesetEvent,
        ai::CreateActionReq,
        schema::{CollectionPolicies, CollectionSchema, FieldDefinition, FieldType},
        script::CreateScriptReq,
    },
    query::QueryOptions,
    security::vault::{MasterKey, Vault},
    storage::StorageBackend,
    workers as jobs,
};
use apexkit_vector::{CandleEmbedder, EmbeddingModelConfig, VectorEngine};
use async_graphql::Value;
use async_graphql::dataloader::DataLoader;
use async_graphql::dynamic::{Field, FieldFuture, Object, Schema, TypeRef};
use metrics_exporter_prometheus::PrometheusBuilder;
use moka::future::Cache;
use serde_json::json;
use std::collections::HashMap;
use std::env;
use std::sync::Arc;
use tokio::sync::{RwLock, broadcast};

use crate::replication::{
    GrpcWriteForwarder, MasterReplicationService, ensure_replica_env, init_master_replica_tracker,
    pb::replication_server::ReplicationServer,
};
use crate::server::router::production_router;
use crate::workspaces_manager::{sandbox::SandboxManager, tenant::TenantManager};
use std::sync::atomic::{AtomicU64, Ordering};

// Shared shutdown trigger channel for zero-downtime binary handover
static SHUTDOWN_TX: std::sync::OnceLock<tokio::sync::watch::Sender<bool>> =
    std::sync::OnceLock::new();

pub fn trigger_graceful_shutdown() {
    if let Some(tx) = SHUTDOWN_TX.get() {
        let _ = tx.send(true);
    }
}

// ============================================================================
// VECTOR ENGINE BRIDGES
// ============================================================================

#[derive(Clone)]
pub struct ApexBridge {
    pub engine: VectorEngine,
    pub ai_request_counter: Arc<AtomicU64>,
}

#[async_trait::async_trait]
impl VectorProvider for ApexBridge {
    async fn embed(&self, text: &str) -> Result<Vec<f32>, String> {
        self.ai_request_counter.fetch_add(1, Ordering::Relaxed);
        let engine = self.engine.clone();
        let text = text.to_string();
        tokio::task::spawn_blocking(move || engine.embedder.embed(&text).map_err(|e| e.to_string()))
            .await
            .map_err(|e| e.to_string())?
    }

    async fn embed_image(&self, base64_image: &str) -> Result<Vec<f32>, String> {
        self.ai_request_counter.fetch_add(1, Ordering::Relaxed);
        let engine = self.engine.clone();
        let image = base64_image.to_string();
        tokio::task::spawn_blocking(move || {
            engine
                .embedder
                .embed_image(&image)
                .map_err(|e| format!("{:?}", e))
        })
        .await
        .map_err(|e| e.to_string())?
    }

    async fn embed_text_for_image_search(&self, text: &str) -> Result<Vec<f32>, String> {
        self.ai_request_counter.fetch_add(1, Ordering::Relaxed);
        let engine = self.engine.clone();
        let text = text.to_string();
        tokio::task::spawn_blocking(move || {
            engine
                .embedder
                .embed_text_for_image_search(&text)
                .map_err(|e| format!("{:?}", e))
        })
        .await
        .map_err(|e| e.to_string())?
    }

    async fn search(
        &self,
        col_id: i64,
        field: &str,
        vec: &[f32],
        limit: usize,
    ) -> Result<Vec<(i64, f32)>, String> {
        Ok(self.engine.index.search(col_id, field, vec, limit))
    }

    async fn index(
        &self,
        col_id: i64,
        rec_id: i64,
        field: &str,
        vec: &[f32],
    ) -> Result<(), String> {
        self.engine.index.insert(col_id, rec_id, field, vec);
        Ok(())
    }

    fn get_and_reset_metrics(&self) -> u64 {
        self.ai_request_counter.swap(0, Ordering::Relaxed)
    }

    fn get_metrics(&self) -> u64 {
        self.ai_request_counter.load(Ordering::Relaxed)
    }
}

pub struct FallbackVectorProvider;

#[async_trait::async_trait]
impl VectorProvider for FallbackVectorProvider {
    async fn embed(&self, _text: &str) -> Result<Vec<f32>, String> {
        Err("Vector Engine failed to initialize. Check server logs.".to_string())
    }
    async fn embed_image(&self, _image: &str) -> Result<Vec<f32>, String> {
        Err("Vector Engine failed to initialize. Check server logs.".to_string())
    }
    async fn embed_text_for_image_search(&self, _text: &str) -> Result<Vec<f32>, String> {
        Err("Vector Engine failed to initialize. Check server logs.".to_string())
    }
    async fn search(
        &self,
        _c: i64,
        _f: &str,
        _v: &[f32],
        _l: usize,
    ) -> Result<Vec<(i64, f32)>, String> {
        Ok(vec![])
    }
    async fn index(&self, _c: i64, _r: i64, _f: &str, _v: &[f32]) -> Result<(), String> {
        Ok(())
    }
}

// ============================================================================
// APPLICATION BOOTSTRAPPER (Entrypoint called by CLI)
// ============================================================================

pub async fn start(port: u16) {
    // Pin APEXKIT_ROOT_DOMAIN to localhost:PORT if not provided
    if env::var("APEXKIT_ROOT_DOMAIN")
        .map(|v| v.trim().is_empty())
        .unwrap_or(true)
    {
        let default_root = format!("localhost:{}", port);
        unsafe {
            env::set_var("APEXKIT_ROOT_DOMAIN", &default_root);
        }
    }

    system::logging::rotate_logs_on_startup("storage/system/logs.db", "storage/system/logs");
    // Assuming logging queue is exported from apexkit_core or your modules
    // let log_rx = apex_core::logging::init_logging_system();
    tracing::info!("System starting up...");

    // --- 1. Master Key Initialization ---
    let master_key_str = env::var("APEXKIT_MASTER_KEY").unwrap_or_else(|_| {
        let new_key = MasterKey::generate();
        println!("\n=======================================================");
        println!(" [SECURITY WARNING] NO MASTER KEY FOUND");
        println!(" Generated new APEXKIT_MASTER_KEY:");
        println!(" {}\n", new_key);
        println!(" 1. COPY this key immediately.");
        println!(
            " 2. ADD it to your .env file: APEXKIT_MASTER_KEY={}",
            new_key
        );
        println!("\n 3. TO BE USED ON SERVER RESTART.");
        println!("=======================================================\n");

        unsafe {
            env::set_var("APEXKIT_MASTER_KEY", &new_key);
        }
        new_key
    });

    let master_key = MasterKey::from_string(master_key_str.clone())
        .expect("Invalid Master Key format (must be 32 bytes base64)");
    let vault = Arc::new(Vault::new(&master_key));

    // --- 2. Metrics & Observability ---
    let builder = PrometheusBuilder::new();
    let handle = builder
        .install_recorder()
        .expect("failed to install Prometheus recorder");

    let master_url = env::var("APEXKIT_MASTER_URL")
        .ok()
        .filter(|s| !s.is_empty());
    let is_replica = master_url.is_some();

    let forwarder: Option<Arc<dyn apexkit_core::batching::WriteForwarder>> =
        if let Some(url) = &master_url {
            Some(Arc::new(GrpcWriteForwarder::new(url.clone())))
        } else {
            None
        };

    // --- 3. Vector Engine Initialization ---
    tracing::info!("Initializing Apex Vector Engine...");
    let active_model_name =
        env::var("APEXKIT_VECTOR_TEXT_MODEL").unwrap_or("all-minilm-l6-v2".to_string());

    let model_config = match active_model_name.as_str() {
        "bge-small" => EmbeddingModelConfig::bge_small_en_v1_5(),
        "bge-base" => EmbeddingModelConfig::bge_base_en_v1_5(),
        "gte-small" => EmbeddingModelConfig::gte_small(),
        "gemma-300m" => EmbeddingModelConfig::gemma_300m(),
        "qwen3-embedding" => EmbeddingModelConfig::qwen3_embedding_0_6b(),
        "gemma-300m-onnx" => EmbeddingModelConfig::gemma_300m_onnx(),
        "qwen3-embedding-onnx" => EmbeddingModelConfig::qwen3_embedding_0_6b_onnx(),
        "custom" => EmbeddingModelConfig::custom(
            env::var("APEXKIT_VECTOR_CUSTOM_REPO")
                .unwrap_or("sentence-transformers/all-MiniLM-L6-v2".to_string()),
            env::var("APEXKIT_VECTOR_CUSTOM_REV").unwrap_or("main".to_string()),
            env::var("APEXKIT_VECTOR_CUSTOM_CONFIG").unwrap_or("config.json".to_string()),
            env::var("APEXKIT_VECTOR_CUSTOM_TOKENIZER").unwrap_or("tokenizer.json".to_string()),
            env::var("APEXKIT_VECTOR_CUSTOM_WEIGHTS").unwrap_or("model.safetensors".to_string()),
            env::var("APEXKIT_VECTOR_CUSTOM_WINDOW")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(512),
            env::var("APEXKIT_VECTOR_CUSTOM_OVERLAP")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(128),
        ),
        _ => EmbeddingModelConfig::default(),
    };

    let (vector_provider, shared_embedder): (Arc<dyn VectorProvider>, Option<Arc<CandleEmbedder>>) =
        match VectorEngine::new(Some(model_config)).await {
            Ok(engine) => {
                tracing::info!("✅ Apex Vector Engine (Candle + HNSW) ready.");
                let embedder_ref = engine.embedder.clone();
                (
                    Arc::new(ApexBridge {
                        engine,
                        ai_request_counter: Arc::new(AtomicU64::new(0)),
                    }),
                    Some(embedder_ref),
                )
            }
            Err(e) => {
                tracing::error!(
                    "⚠️ Failed to init Vector Engine: {}. AI features will be disabled.",
                    e
                );
                (Arc::new(FallbackVectorProvider), None)
            }
        };

    // --- 4. Database Setup ---
    let (sqlite_event_tx, _sqlite_event_rx) = broadcast::channel::<ChangesetEvent>(1000);

    ensure_replica_env("storage/system").await;

    let raw_db = match a_new_database_connection(
        vector_provider.clone(),
        forwarder.clone(),
        if !is_replica {
            Some(sqlite_event_tx.clone())
        } else {
            None
        },
    )
    .await
    {
        Ok(db) => db,
        Err(e) => {
            tracing::error!("Failed to connect to database: {}", e);
            return;
        }
    };

    let cached_db = Arc::new(CachedDb::new(Arc::new(raw_db)));

    // Ensure Background Logging Task is Spawened if using custom logging queues
    // tokio::spawn(async move { apex_core::logging::start_log_worker(log_rx, cached_db.clone()).await; });

    // --- 5. HNSW Index Hydration ---
    let mut total_vectors_loaded = 0;

    // Fetch both model signatures
    let active_text_model = apexkit_vector::get_current_text_model();
    let active_vision_model = apexkit_vector::get_current_vision_model();

    tracing::info!(
        "Reloading HNSW index from vectors database for models '{}' and '{}'...",
        active_text_model,
        active_vision_model
    );

    if let Ok(all_collections) = cached_db.list_collections().await {
        for col in &all_collections {
            // Check for BOTH text and image vectors
            for active_model in [&active_text_model, &active_vision_model] {
                // Paginated Hydration to prevent OOM
                let mut offset = 0;
                let limit = 2000;

                loop {
                    if let Ok(vecs) = cached_db
                        .get_vectors_for_collection(col.id, active_model, limit, offset)
                        .await
                    {
                        if vecs.is_empty() {
                            break;
                        }
                        for (rec_id, field_name, vector) in vecs {
                            vector_provider
                                .index(col.id, rec_id, &field_name, &vector)
                                .await
                                .ok();
                            total_vectors_loaded += 1;
                        }
                        offset += limit;
                        // Yield CPU back to Tokio to prevent freezing during startup
                        tokio::task::yield_now().await;
                    } else {
                        break;
                    }
                }
            }
        }
    }
    tracing::info!(
        "HNSW index reload complete. {} vectors loaded.",
        total_vectors_loaded
    );

    if let Err(e) = cached_db.recover_indexes().await {
        tracing::error!("Index Recovery Failed: {}", e);
    }

    // --- 6. Seeding ---
    if let Err(e) = seed_admin(cached_db.as_ref()).await {
        tracing::error!("Failed to seed admin: {}", e);
    }
    if let Err(e) = seed_ai_actions(cached_db.as_ref()).await {
        tracing::error!("Failed to seed AI actions: {}", e);
    }
    if let Err(e) = seed_default_scripts(cached_db.as_ref()).await {
        tracing::error!("Failed to seed default scripts: {}", e);
    }

    // --- 7. Managers & State Initialization ---
    let tenant_manager = Arc::new(TenantManager::new(
        shared_embedder.clone(),
        cached_db.clone(),
        500,
        forwarder.clone(),
        if !is_replica {
            Some(sqlite_event_tx.clone())
        } else {
            None
        },
    ));

    let sandbox_manager = Arc::new(SandboxManager::new(
        shared_embedder.clone(),
        forwarder.clone(),
        if !is_replica {
            Some(sqlite_event_tx.clone())
        } else {
            None
        },
    ));

    let job_context = Arc::new(GlobalJobContext {
        root_db: cached_db.clone(),
        root_vector_provider: vector_provider.clone(),
        tenant_manager: tenant_manager.clone(),
        sandbox_manager: sandbox_manager.clone(),
        vault: vault.clone(),
    });

    let job_queue = jobs::start_background_worker(job_context, vault.clone());

    // Embedded docs are synced through the worker queue so embedding never blocks server binding.
    let docs_db: Arc<dyn Db> = cached_db.clone();
    let docs_queue = job_queue.clone();
    tokio::spawn(async move {
        if let Err(e) = seed_docs(docs_db, docs_queue).await {
            tracing::error!("Failed to seed _docs collection: {}", e);
        }
    });

    let (tx, _rx) = broadcast::channel::<apexkit_core::realtime::DbEvent>(100);

    let storage: Arc<dyn StorageBackend> = Arc::new(api::storage::DynamicStorage::new(
        cached_db.clone(),
        vault.clone(),
        None,
        "/api/v1/storage/file/".to_string(),
    ));

    let scheduler = system::scheduler::SchedulerService::new().await;
    let scheduler_arc = Arc::new(RwLock::new(scheduler));

    let relation_loader = Arc::new(DataLoader::new(
        crate::graphql::dataloaders::RelationLoader::new(cached_db.clone()),
        tokio::spawn,
    ));

    let empty_schema = Schema::build("Query", None, None)
        .register(Object::new("Query").field(Field::new(
            "status",
            TypeRef::named(TypeRef::STRING),
            |_| FieldFuture::new(async { Ok(Some(Value::from("Initializing..."))) }),
        )))
        .finish()
        .unwrap();

    // Initialize Virtual Dev File System
    let vfs = apexkit_core::scripting::module_loader::VfsState::new();

    let script_engine = Arc::new(
        apexkit_core::scripting::ScriptEngine::with_vfs(vfs.clone(), Some(cached_db.clone())).await,
    );
    let embedder = Arc::new(apexkit_core::embeddings::EmbedderService::new());

    let state = AppState {
        db: cached_db.clone(),
        tenant_manager,
        sandbox_manager,
        queue: job_queue,
        metrics: Some(handle),
        tx,
        storage,
        vault,
        schema: Arc::new(RwLock::new(empty_schema.clone())),
        scheduler: scheduler_arc.clone(),
        script_engine,
        thumb_cache: Cache::builder().max_capacity(1000).build(),
        embedder,
        vector_provider,
        port,
        root_script_cache: Cache::builder().max_capacity(1000).build(),
        record_count_cache: Cache::builder().max_capacity(10_000).build(),
        rate_limiters: Cache::builder().max_capacity(100).build(),
        vfs,
    };

    // --- 8. Master/Replica Sync Hookup ---
    if let Ok(m_url) = env::var("APEXKIT_MASTER_URL")
        && !m_url.is_empty()
    {
        let state_clone = state.clone();
        let mut rx = crate::replication::get_db_sync_tx().subscribe();

        // [NEW]: Replica Upstream Realtime Forwarder
        let mut replica_rt_rx = state.tx.subscribe();
        let master_url = m_url.clone();
        let master_key = master_key_str.clone();

        tokio::spawn(async move {
            let client = reqwest::Client::new();
            while let Ok(evt) = replica_rt_rx.recv().await {
                // Forward ANY event (Insert, Update, Delete, Custom) that originated locally on this edge node to the Master
                if evt.is_from_current_node() {
                    let url = format!("{}/replication/realtime", master_url.trim_end_matches('/'));
                    let _ = client
                        .post(&url)
                        .header("Authorization", format!("Bearer {}", master_key))
                        .json(&evt)
                        .send()
                        .await;
                }
            }
        });

        tokio::spawn(async move {
            crate::replication::ws_streamer::start_event_streamer(m_url, Some(state_clone.clone()))
                .await;
        });

        let state_for_apply = state.clone();
        tokio::spawn(async move {
            loop {
                if let Ok(event) = rx.recv().await {
                    // [NEW]: Catch tunneled Realtime events and broadcast them locally
                    if event.db_name == "__realtime__" {
                        if let Ok(rt_evt) = serde_json::from_slice::<apexkit_core::realtime::DbEvent>(
                            &event.changeset,
                        ) {
                            // Only broadcast events that originated from OTHER nodes in the cluster
                            if !rt_evt.is_from_current_node() {
                                let _ = state_for_apply.tx.send(rt_evt);
                            }
                        }
                        continue;
                    }

                    let db_path =
                        crate::replication::get_db_path_from_scope(&event.scope, &event.db_name);
                    if db_path.is_empty() || db_path.ends_with("logs.db") {
                        continue;
                    }

                    let state_clone = state_for_apply.clone();
                    tokio::task::spawn_blocking(move || {
                        if let Ok(conn) = rusqlite::Connection::open(&db_path) {
                            let mut input = event.changeset.as_slice();
                            let _ = conn.apply_strm(
                                &mut input,
                                None::<fn(&str) -> bool>,
                                |_conflict_type, _item| {
                                    rusqlite::session::ConflictAction::SQLITE_CHANGESET_REPLACE
                                },
                            );
                        }
                    })
                    .await
                    .unwrap();

                    // Cache Invalidation
                    if event.scope == "root" {
                        let _ = state_clone.db.reload_connections().await;
                    } else if event.scope.starts_with("tenant:") {
                        let tid = event.scope.strip_prefix("tenant:").unwrap();
                        state_clone.tenant_manager.invalidate(tid).await;
                    } else if event.scope.starts_with("sandbox:") {
                        let sid = event.scope.strip_prefix("sandbox:").unwrap();
                        state_clone.sandbox_manager.invalidate(sid).await;
                    }
                }
            }
        });
    }

    if !is_replica {
        // [NEW]: Master Downstream Realtime Forwarder
        let mut master_rt_rx = state.tx.subscribe();
        let repl_tx = sqlite_event_tx.clone();

        tokio::spawn(async move {
            while let Ok(evt) = master_rt_rx.recv().await {
                let scope_str = match &evt {
                    apexkit_core::realtime::DbEvent::Insert { scope, .. }
                    | apexkit_core::realtime::DbEvent::Update { scope, .. }
                    | apexkit_core::realtime::DbEvent::Delete { scope, .. }
                    | apexkit_core::realtime::DbEvent::Custom { scope, .. } => match scope {
                        apexkit_core::realtime::EventScope::Root => "root".to_string(),
                        apexkit_core::realtime::EventScope::Tenant(id) => format!("tenant:{}", id),
                        apexkit_core::realtime::EventScope::Sandbox(id) => {
                            format!("sandbox:{}", id)
                        }
                        apexkit_core::realtime::EventScope::Channel(c) => format!("channel:{}", c),
                    },
                };

                // Wrap the Realtime Event as a fake SQLite Changeset payload
                let _ = repl_tx.send(apexkit_core::models::ChangesetEvent {
                    scope: scope_str,
                    db_name: "__realtime__".to_string(),
                    changeset: serde_json::to_vec(&evt).unwrap_or_default(),
                });
            }
        });
    }

    // --- 9. Final Setup & HTTP Bind ---
    let gql_schema = match crate::graphql::builder::build_schema(state.clone(), relation_loader)
        .await
    {
        Ok(schema) => schema,
        Err(e) => {
            tracing::error!(
                "[Startup Shield] Failed to build full GraphQL schema: {}. Falling back to safe minimal schema.",
                e
            );
            empty_schema
        }
    };

    {
        let mut lock = state.schema.write().await;
        *lock = gql_schema;
    }

    scheduler_arc.read().await.load_jobs(state.clone()).await;

    // Compression is part of `production_router`, which negotiates brotli vs
    // gzip via the Accept-Encoding header.
    let axum_app = production_router(state.clone());

    // Bind socket with SO_REUSEADDR and SO_REUSEPORT for seamless process handover
    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    let socket = if addr.is_ipv4() {
        tokio::net::TcpSocket::new_v4().expect("Failed to create IPv4 socket")
    } else {
        tokio::net::TcpSocket::new_v6().expect("Failed to create IPv6 socket")
    };

    socket
        .set_reuseaddr(true)
        .expect("Failed to set SO_REUSEADDR");
    #[cfg(unix)]
    let _ = socket.set_reuseport(true);

    socket.bind(addr).expect("Failed to bind socket address");
    let listener = socket.listen(2048).expect("Failed to listen on socket");

    tracing::info!(
        "ApexKit listening on {} (SO_REUSEPORT enabled)",
        listener.local_addr().unwrap()
    );

    // Setup graceful shutdown watch channel
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::watch::channel(false);
    let _ = SHUTDOWN_TX.set(shutdown_tx);

    let graceful_signal = async move {
        while !*shutdown_rx.borrow() {
            if shutdown_rx.changed().await.is_err() {
                break;
            }
        }
        tracing::info!("🛑 Graceful shutdown signal received. Draining in-flight connections...");
    };

    if is_replica {
        tracing::info!("Running in REPLICA mode. Forwarding writes to Master via gRPC.");
        axum::serve(
            listener,
            axum_app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(graceful_signal)
        .await
        .unwrap();

        // Allow kernel TCP stack 500ms to complete FIN/ACK handshake before process exits
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    } else {
        tracing::info!("Running in MASTER mode. Multiplexing HTTP and gRPC.");

        init_master_replica_tracker(sqlite_event_tx.clone()).await;

        let master_service = ReplicationServer::new(MasterReplicationService {
            event_tx: sqlite_event_tx.clone(),
            state: state.clone(),
        })
        .max_decoding_message_size(100 * 1024 * 1024)
        .max_encoding_message_size(100 * 1024 * 1024);

        let grpc_service = tonic::service::interceptor::InterceptedService::new(
            master_service,
            crate::replication::server_auth_interceptor,
        );

        let grpc_router = axum::Router::new()
            .route_service(
                "/replication.Replication/ExecuteWrite",
                grpc_service.clone(),
            )
            .route_service(
                "/replication.Replication/FetchDbSnapshot",
                grpc_service.clone(),
            )
            .route_service(
                "/replication.Replication/StreamEvents",
                grpc_service.clone(),
            )
            .route_service("/replication.Replication/SyncFile", grpc_service);

        let multiplexed_app = grpc_router.merge(axum_app);

        axum::serve(
            listener,
            multiplexed_app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(graceful_signal)
        .await
        .unwrap();

        // Allow kernel TCP stack 500ms to complete FIN/ACK handshake before process exits
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
}

// ============================================================================
// SYSTEM SEEDERS
// ============================================================================

async fn seed_admin(db: &impl Db) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let email = "admin@apexkit.io";
    if db.get_user_by_email(email).await?.is_none() {
        let hash = apexkit_core::auth::hash_password("password")?;
        db.create_user(email, &hash, "admin", None).await?;
        tracing::info!("Seeded admin user: {}", email);
    }
    if db.get_config("policy_users").await?.is_none() {
        let default_policy = apexkit_core::models::schema::CollectionPolicies {
            read: "admin || owner:id".to_string(),
            create: "public".to_string(),
            update: "admin || owner:id".to_string(),
            delete: "admin".to_string(),
        };
        db.set_config(
            "policy_users",
            &serde_json::to_value(default_policy)?,
            false,
        )
        .await?;
        tracing::info!("Seeded default user policies");
    }
    Ok(())
}

async fn seed_ai_actions(db: &impl Db) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let actions = vec![
        CreateActionReq {
            name: "Generate Image".to_string(),
            slug: "generate-image".to_string(),
            model: "gemini-2.5-flash-image".to_string(),
            system_prompt: Some("You are a creative image generation assistant.".to_string()),
            template: "{{prompt}}".to_string(),
            config: None
        },
        CreateActionReq {
            name: "Content Editor".to_string(),
            slug: "content-editor".to_string(),
            model: "gemini-2.5-flash-lite".to_string(),
            system_prompt: Some("You are an expert content editor. Use Google Search to ensure information is accurate. Respond in Markdown.".to_string()),
            template: "User Request: {{prompt}}\n\nOriginal Text:\n{{originalText}}".to_string(),
            config: None
        },
        CreateActionReq {
            name: "Edit Image".to_string(),
            slug: "edit-image".to_string(),
            model: "gemini-2.5-flash-image".to_string(),
            system_prompt: Some("You are an expert image editor.".to_string()),
            template: "Edit the attached image based on this instruction: {{prompt}}".to_string(),
            config: None
        }
    ];

    for action in actions {
        if db.get_ai_action(&action.slug).await?.is_none() {
            tracing::info!("Seeding AI Action: {}", action.name);
            db.create_ai_action(action).await?;
        }
    }
    Ok(())
}

const DOCS_COLLECTION: &str = "_docs";

fn docs_field(
    r#type: FieldType,
    required: bool,
    ose_indexed: bool,
    sql_indexed: bool,
    vectorize: bool,
    position: i32,
    uid: &str,
    unique: Option<bool>,
) -> FieldDefinition {
    FieldDefinition {
        r#type,
        required,
        default: None,
        ose_indexed,
        sql_indexed,
        vectorize,
        auto: false,
        position,
        uid: uid.to_string(),
        unique,
        min: None,
        max: None,
        min_length: None,
        max_length: None,
        pattern: None,
        options: None,
        mime_types: None,
        max_size: None,
        dimension: None,
        relation_to: None,
    }
}

/// Read-only reference store for the documentation embedded in the binary.
fn build_docs_schema() -> CollectionSchema {
    let mut fields = HashMap::new();

    fields.insert(
        "file_path".to_string(),
        docs_field(
            FieldType::String,
            true,
            true,
            true,
            false,
            0,
            "docs_file_path",
            Some(true),
        ),
    );
    fields.insert(
        "title".to_string(),
        docs_field(
            FieldType::String,
            true,
            true,
            false,
            false,
            1,
            "docs_title",
            None,
        ),
    );
    fields.insert(
        "content".to_string(),
        docs_field(
            FieldType::Text,
            true,
            true,
            false,
            true,
            2,
            "docs_content",
            None,
        ),
    );

    CollectionSchema {
        fields,
        policies: CollectionPolicies {
            read: "public".to_string(),
            create: "admin".to_string(),
            update: "admin".to_string(),
            delete: "admin".to_string(),
        },
        relations: HashMap::new(),
        field_history: HashMap::new(),
        composite_unique: vec![],
    }
}

/// First `# Heading` in the Markdown, else a humanized file stem.
fn extract_doc_title(file_path: &str, content: &str) -> String {
    for line in content.lines() {
        if let Some(heading) = line.trim().strip_prefix("# ") {
            let heading = heading.trim();
            if !heading.is_empty() {
                return heading.to_string();
            }
        }
    }
    std::path::Path::new(file_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(file_path)
        .replace(['-', '_'], " ")
}

/// Syncs the embedded Markdown docs into `_docs`: inserts new files, updates changed
/// ones, prunes deleted ones, and queues embedding/index jobs only when needed.
async fn seed_docs(
    db: Arc<dyn Db>,
    queue: jobs::JobQueue,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let schema = build_docs_schema();

    let col_id = match db
        .list_collections()
        .await?
        .into_iter()
        .find(|c| c.name == DOCS_COLLECTION)
    {
        Some(existing) => existing.id,
        None => {
            tracing::info!("Seeding collection: {}", DOCS_COLLECTION);
            db.create_collection(DOCS_COLLECTION, &Some(schema.clone()), None)
                .await?
        }
    };

    let model = apexkit_vector::get_current_text_model();

    // Snapshot existing rows before deleting any: paginating while pruning would
    // shift the offsets and skip rows.
    let mut existing: HashMap<String, (i64, serde_json::Value)> = HashMap::new();
    let mut offset = 0u64;
    loop {
        let page = db
            .list_records(
                col_id,
                QueryOptions {
                    limit: Some(500),
                    offset: Some(offset),
                    ..Default::default()
                },
            )
            .await?;
        if page.items.is_empty() {
            break;
        }
        offset += page.items.len() as u64;
        for rec in page.items {
            if let Some(path) = rec.data.get("file_path").and_then(|v| v.as_str()) {
                existing.insert(path.to_string(), (rec.id, rec.data.clone()));
            }
        }
    }

    let mut inserted = 0usize;
    let mut updated = 0usize;
    let mut embedded = 0usize;

    for raw_path in docs_embed::EmbeddedDocs::iter() {
        let file_path = raw_path.replace('\\', "/");
        if !file_path.ends_with(".md") {
            continue;
        }
        let Some(file) = docs_embed::EmbeddedDocs::get(file_path.as_str()) else {
            continue;
        };
        let content = String::from_utf8_lossy(&file.data).into_owned();
        if content.trim().is_empty() {
            continue;
        }
        let title = extract_doc_title(&file_path, &content);
        let payload = json!({
            "file_path": file_path,
            "title": title,
            "content": content,
        });

        let (record_id, changed) = match existing.remove(&file_path) {
            Some((record_id, data)) => {
                let changed = data.get("title").and_then(|v| v.as_str()) != Some(title.as_str())
                    || data.get("content").and_then(|v| v.as_str()) != Some(content.as_str());
                if changed {
                    db.update_record(col_id, record_id, &payload).await?;
                    updated += 1;
                }
                (record_id, changed)
            }
            None => {
                let record_id = db.create_record(col_id, &payload).await?;
                inserted += 1;
                (record_id, true)
            }
        };

        let has_vector = db
            .has_vector(col_id, record_id, "content", &model)
            .await
            .unwrap_or(false);

        if changed || !has_vector {
            queue
                .enqueue(jobs::Job::GenerateEmbedding {
                    tenant_id: None,
                    collection_id: col_id,
                    record_id,
                    field_name: "content".to_string(),
                    content: content.clone(),
                    content_type: "text".to_string(),
                    model: model.clone(),
                })
                .await;
            embedded += 1;
        }

        if changed {
            queue
                .enqueue(jobs::Job::IndexRecord {
                    tenant_id: None,
                    collection_id: col_id,
                    record_id,
                    data: payload,
                    schema: schema.clone(),
                })
                .await;
        }
    }

    let pruned = existing.len();
    for (path, (record_id, _)) in existing {
        if let Err(e) = db.delete_record(col_id, record_id).await {
            tracing::warn!("Failed to prune stale doc '{}': {}", path, e);
        }
    }

    tracing::info!(
        "_docs sync complete: {} inserted, {} updated, {} pruned, {} embeddings queued (model '{}')",
        inserted,
        updated,
        pruned,
        embedded,
        model
    );

    Ok(())
}

const DOCS_SCRIPT_NAME: &str = "apexkit-docs";

const DOCS_SCRIPT_CODE: &str = r##"
const USAGE = `ApexKit docs vector search
==========================

Endpoints (both paths hit the same handler):
  GET  /api/v1/webhook/apexkit-docs     alias: /api/v1/run/apexkit-docs
  POST /api/v1/webhook/apexkit-docs     alias: /api/v1/run/apexkit-docs

GET returns this usage text as text/plain.
POST returns ranked matches from the embedded documentation collection.

POST body (application/json):
  {
    "query": "how do RLS policies compile to SQL?",  // required, non-empty string
    "limit": 3                                        // optional, 1..20, default 3
  }

POST response (application/json):
  {
    "query": "...",
    "limit": 3,
    "mode": "vector",        // "keyword" when the embedder is unavailable
    "count": 3,
    "results": [
      {
        "id": 12,
        "file_path": "usage/auth.md",
        "title": "Authentication",
        "score": 0.8742,     // cosine similarity, higher is closer
        "distance": 0.5016,  // raw L2 distance, null in keyword mode
        "content": "..."
      }
    ]
  }

Examples:
  curl http://localhost:5000/api/v1/webhook/apexkit-docs
  curl -X POST http://localhost:5000/api/v1/webhook/apexkit-docs \\
    -H "Content-Type: application/json" \\
    -d '{"query":"how does vector search work","limit":3}'
`;

const TEXT = { "Content-Type": "text/plain; charset=utf-8" };
const JSON_HEADERS = { "Content-Type": "application/json" };

function shape(record, score, distance) {
  return {
    id: record.id,
    file_path: record.data?.file_path ?? "",
    title: record.data?.title ?? "",
    score: Number(score.toFixed(4)),
    distance: distance === null ? null : Number(distance.toFixed(4)),
    content: record.data?.content ?? "",
  };
}

export default async function (req) {
  const method = (req.method || "GET").toUpperCase();

  if (method === "GET") {
    return new Response(USAGE, { status: 200, headers: TEXT });
  }

  if (method !== "POST") {
    return new Response("Method Not Allowed. Use GET or POST.", {
      status: 405,
      headers: { ...TEXT, Allow: "GET, POST" },
    });
  }

  let body = {};
  try {
    body = (await req.json()) || {};
  } catch (e) {
    body = {};
  }

  const query = typeof body.query === "string" ? body.query.trim() : "";
  if (!query) {
    return new Response(
      { error: "Missing required field 'query' (non-empty string). Send GET for usage." },
      { status: 400, headers: JSON_HEADERS }
    );
  }

  const requested = Number(body.limit === undefined || body.limit === null ? 3 : body.limit);
  const limit = Number.isFinite(requested)
    ? Math.min(Math.max(Math.trunc(requested), 1), 20)
    : 3;

  let mode = "vector";
  let results = [];

  try {
    const queryVector = await $ai.embed(query);
    const matches = await $db.records.searchVector("_docs", "content", queryVector, limit);
    results = (matches || []).map(([record, distance]) => {
      const d = Number(distance) || 0;
      // Embeddings are L2-normalized, so cosine similarity is 1 - d^2 / 2.
      return shape(record, 1 - (d * d) / 2, d);
    });
  } catch (e) {
    // No embedder on this node: fall back to the Tantivy keyword index.
    mode = "keyword";
    try {
      const hits = await $db.records.instantSearch("_docs", query, limit);
      for (const hit of hits || []) {
        try {
          const record = await $db.records.get("_docs", hit.id);
          if (record) results.push(shape(record, Number(hit.score) || 0, null));
        } catch (inner) {
          // Skip a single unreadable hit rather than failing the whole search.
        }
      }
    } catch (fallbackError) {
      // Both backends are down (index still warming up): report instead of 500.
      return new Response(
        { query, limit, mode, count: 0, results: [], error: String(fallbackError) },
        { status: 200, headers: JSON_HEADERS }
      );
    }
  }

  return new Response(
    { query, limit, mode, count: results.length, results },
    { status: 200, headers: JSON_HEADERS }
  );
}
"##;

async fn seed_default_scripts(
    db: &impl Db,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    if db.get_script_by_name(DOCS_SCRIPT_NAME).await?.is_none() {
        tracing::info!("Seeding default script: {}", DOCS_SCRIPT_NAME);

        db.create_script(CreateScriptReq {
            name: DOCS_SCRIPT_NAME.to_string(),
            trigger_type: "manual".to_string(),
            target_collection: None,
            active: true,
            visibility: "public".to_string(),
            metadata: None,
            code: DOCS_SCRIPT_CODE.trim().to_string(),
        })
        .await?;
    }

    // `apexkit-docs` supersedes the placeholder roles script on databases seeded
    // before the swap.
    if let Some(legacy) = db.get_script_by_name("apex-auth-roles").await? {
        tracing::info!("Removing superseded seed script: apex-auth-roles");
        db.delete_script(legacy.id).await?;
    }

    Ok(())
}
