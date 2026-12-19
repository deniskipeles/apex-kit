use crate::Db;
use crate::auth::User;
use crate::database::traits::{
    AiActionStore, AiSessionStore, ApiKeyStore, AuditStore, AuthTokenStore, CollectionStore,
    ConfigStore, ConnectionStore, DashboardStore, FileStore, OAuthStore, PluginStore,
    QueryEngineStore, RecordStore, RelationStore, SandboxStore, ScriptStore, SearchStore,
    TemplateStore, TenantStore, UserStore, VectorStore,
};
use crate::models;
use crate::models::ApiKey;
use crate::models::ListResult;
use crate::models::ai::{AiSession, Plugin};
use crate::models::{Collection, Record, ai as ai_models, schema::CollectionSchema};
use crate::query::QueryOptions;
use async_trait::async_trait;
use moka::future::Cache;
use serde_json::Value;
use std::error::Error as StdError;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone)]
pub struct CachedDb {
    inner: Arc<dyn Db>,
    collection_cache: Cache<i64, Arc<Collection>>,
    // Key: (collection_id, record_id)
    record_cache: Cache<(i64, i64), Arc<Record>>,
    // Cache templates by slug
    template_cache: Cache<String, Arc<models::Template>>,
}

impl CachedDb {
    pub fn new(inner: Arc<dyn Db>) -> Self {
        let is_replica = std::env::var("APEXKIT_MASTER_URL").is_ok();
        Self {
            inner,
            collection_cache: Cache::builder()
                .time_to_live(Duration::from_secs(if is_replica { 5 } else { 3600 }))
                .build(),
            record_cache: Cache::builder()
                .time_to_live(Duration::from_secs(if is_replica { 2 } else { 300 }))
                .max_capacity(10_000)
                .build(),
            template_cache: Cache::builder()
                .time_to_live(Duration::from_secs(if is_replica { 5 } else { 300 }))
                .build(),
        }
    }
}

#[async_trait]
impl CollectionStore for CachedDb {
    async fn create_collection(
        &self,
        name: &str,
        schema: &Option<CollectionSchema>,
        index: Option<String>,
    ) -> Result<i64, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.create_collection(name, schema, index).await
    }

    async fn get_collection(
        &self,
        id: i64,
    ) -> Result<Option<Collection>, Box<dyn std::error::Error + Send + Sync>> {
        if let Some(cached) = self.collection_cache.get(&id).await {
            return Ok(Some((*cached).clone()));
        }

        let result = self.inner.get_collection(id).await?;
        if let Some(col) = &result {
            self.collection_cache
                .insert(id, Arc::new(col.clone()))
                .await;
        }
        Ok(result)
    }

    async fn list_collections(
        &self,
    ) -> Result<Vec<Collection>, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.list_collections().await
    }

    async fn update_collection(
        &self,
        id: i64,
        name: Option<String>,
        schema: Option<CollectionSchema>,
    ) -> Result<Collection, Box<dyn std::error::Error + Send + Sync>> {
        let res = self.inner.update_collection(id, name, schema).await?;
        self.collection_cache.invalidate(&id).await;
        Ok(res)
    }

    async fn delete_collection(
        &self,
        id: i64,
    ) -> std::result::Result<(), Box<dyn StdError + Send + Sync>> {
        self.inner.delete_collection(id).await?;
        self.collection_cache.invalidate(&id).await;
        Ok(())
    }
}

#[async_trait]
impl RecordStore for CachedDb {
    async fn create_record(
        &self,
        collection_id: i64,
        data: &Value,
    ) -> Result<i64, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.create_record(collection_id, data).await
    }

    async fn import_record(
        &self,
        collection_id: i64,
        record_id: i64,
        data: &Value,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let res = self
            .inner
            .import_record(collection_id, record_id, data)
            .await;
        self.record_cache
            .invalidate(&(collection_id, record_id))
            .await;
        res
    }

    async fn get_record(
        &self,
        collection_id: i64,
        record_id: i64,
        expand: Option<String>,
    ) -> Result<Option<Record>, Box<dyn std::error::Error + Send + Sync>> {
        if expand.as_ref().is_some_and(|ex| !ex.trim().is_empty()) {
            return self
                .inner
                .get_record(collection_id, record_id, expand)
                .await;
        }

        let key = (collection_id, record_id);
        if let Some(cached) = self.record_cache.get(&key).await {
            return Ok(Some((*cached).clone()));
        }

        let result = self
            .inner
            .get_record(collection_id, record_id, None)
            .await?;
        if let Some(rec) = &result {
            self.record_cache.insert(key, Arc::new(rec.clone())).await;
        }
        Ok(result)
    }

    async fn list_records(
        &self,
        collection_id: i64,
        options: QueryOptions,
    ) -> Result<ListResult, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.list_records(collection_id, options).await
    }

    async fn update_record(
        &self,
        collection_id: i64,
        record_id: i64,
        data: &Value,
    ) -> Result<Record, Box<dyn std::error::Error + Send + Sync>> {
        let res = self
            .inner
            .update_record(collection_id, record_id, data)
            .await?;
        self.record_cache
            .invalidate(&(collection_id, record_id))
            .await;
        Ok(res)
    }

    async fn delete_record(
        &self,
        collection_id: i64,
        record_id: i64,
    ) -> std::result::Result<(), Box<dyn StdError + Send + Sync>> {
        self.inner.delete_record(collection_id, record_id).await?;
        self.record_cache
            .invalidate(&(collection_id, record_id))
            .await;
        Ok(())
    }
}

#[async_trait]
impl SearchStore for CachedDb {
    async fn instant_search(
        &self,
        collection_id: i64,
        query: &str,
        limit: usize,
    ) -> Result<Vec<models::InstantResult>, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.instant_search(collection_id, query, limit).await
    }

    async fn recover_indexes(
        &self,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.inner.recover_indexes().await
    }

    async fn index_record_search(
        &self,
        c: i64,
        r: i64,
        d: &Value,
        s: &CollectionSchema,
    ) -> std::result::Result<(), Box<dyn StdError + Send + Sync>> {
        self.inner.index_record_search(c, r, d, s).await
    }

    async fn delete_record_search(
        &self,
        c: i64,
        r: i64,
    ) -> std::result::Result<(), Box<dyn StdError + Send + Sync>> {
        self.inner.delete_record_search(c, r).await
    }

    async fn reindex_collection(
        &self,
        id: i64,
    ) -> std::result::Result<(), Box<dyn StdError + Send + Sync>> {
        self.inner.reindex_collection(id).await
    }
}

#[async_trait]
impl UserStore for CachedDb {
    async fn create_user(
        &self,
        email: &str,
        password_hash: &str,
        role: &str,
        metadata: Option<serde_json::Value>,
    ) -> Result<User, Box<dyn std::error::Error + Send + Sync>> {
        self.inner
            .create_user(email, password_hash, role, metadata)
            .await
    }

    async fn import_user(
        &self,
        id: i64,
        email: &str,
        password_hash: &str,
        role: &str,
        metadata: Option<Value>,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.inner
            .import_user(id, email, password_hash, role, metadata)
            .await
    }

    async fn get_user_by_email(
        &self,
        email: &str,
    ) -> Result<Option<User>, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.get_user_by_email(email).await
    }

    async fn list_users(
        &self,
        query: Option<String>,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<User>, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.list_users(query, limit, offset).await
    }

    async fn count_users(
        &self,
        query: Option<String>,
    ) -> Result<i64, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.count_users(query).await
    }

    async fn get_users_by_ids(
        &self,
        ids: &[i64],
    ) -> Result<Vec<User>, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.get_users_by_ids(ids).await
    }

    async fn delete_user(
        &self,
        id: i64,
    ) -> std::result::Result<(), Box<dyn StdError + Send + Sync>> {
        self.inner.delete_user(id).await
    }

    async fn update_user(
        &self,
        id: i64,
        email: Option<String>,
        role: Option<String>,
        metadata: Option<serde_json::Value>,
        password: Option<String>,
    ) -> std::result::Result<User, Box<dyn StdError + Send + Sync>> {
        self.inner
            .update_user(id, email, role, metadata, password)
            .await
    }
}

#[async_trait]
impl OAuthStore for CachedDb {
    async fn get_user_by_oauth(
        &self,
        provider: &str,
        provider_id: &str,
    ) -> std::result::Result<Option<User>, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.get_user_by_oauth(provider, provider_id).await
    }

    async fn link_oauth(
        &self,
        user_id: i64,
        provider: &str,
        provider_id: &str,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.inner.link_oauth(user_id, provider, provider_id).await
    }
}

#[async_trait]
impl AuthTokenStore for CachedDb {
    async fn create_auth_token(
        &self,
        user_id: i64,
        token_type: &str,
        token: &str,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.inner
            .create_auth_token(user_id, token_type, token)
            .await
    }

    async fn consume_auth_token(
        &self,
        token: &str,
        token_type: &str,
    ) -> std::result::Result<Option<i64>, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.consume_auth_token(token, token_type).await
    }

    async fn set_user_verified(
        &self,
        user_id: i64,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.inner.set_user_verified(user_id).await
    }
}

#[async_trait]
impl TenantStore for CachedDb {
    async fn register_tenant(
        &self,
        id: &str,
        owner_id: Option<i64>,
        name: Option<String>,
        tier: Option<String>,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.inner.register_tenant(id, owner_id, name, tier).await
    }

    async fn get_tenant_status(
        &self,
        tenant_id: &str,
    ) -> std::result::Result<String, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.get_tenant_status(tenant_id).await
    }

    async fn update_tenant_status(
        &self,
        tenant_id: &str,
        status: &str,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.inner.update_tenant_status(tenant_id, status).await
    }

    async fn update_tenant_full(
        &self,
        id: &str,
        n: Option<String>,
        s: Option<String>,
        t: Option<String>,
        mv: Option<i64>,
        ms: Option<i64>,
        ma: Option<i64>,
        msse: Option<i64>,
        mws: Option<i64>,
    ) -> std::result::Result<(), Box<dyn StdError + Send + Sync>> {
        self.inner
            .update_tenant_full(id, n, s, t, mv, ms, ma, msse, mws)
            .await
    }

    async fn delete_tenant_metadata(
        &self,
        id: &str,
    ) -> std::result::Result<(), Box<dyn StdError + Send + Sync>> {
        self.inner.delete_tenant_metadata(id).await
    }

    async fn list_tenants(
        &self,
    ) -> std::result::Result<Vec<models::Tenant>, Box<dyn StdError + Send + Sync>> {
        self.inner.list_tenants().await
    }

    async fn get_tenant_disk_usage(
        &self,
        tenant_id: &str,
    ) -> std::result::Result<u64, Box<dyn StdError + Send + Sync>> {
        self.inner.get_tenant_disk_usage(tenant_id).await
    }

    async fn update_tenant_stats(
        &self,
        tenant_id: &str,
        storage_mb: f64,
        vectors: i64,
        ai_requests: i64,
    ) -> std::result::Result<(), Box<dyn StdError + Send + Sync>> {
        self.inner
            .update_tenant_stats(tenant_id, storage_mb, vectors, ai_requests)
            .await
    }
}

#[async_trait]
impl SandboxStore for CachedDb {
    async fn register_sandbox(
        &self,
        id: &str,
        owner_id: Option<i64>,
        name: Option<String>,
        expires_at: Option<String>,
        scope: &str,
        tenant_id: Option<String>,
        max_storage_mb: i64,
        max_vectors: i64,
        max_ai_requests: i64,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.inner
            .register_sandbox(
                id,
                owner_id,
                name,
                expires_at,
                scope,
                tenant_id,
                max_storage_mb,
                max_vectors,
                max_ai_requests,
            )
            .await
    }

    async fn list_sandboxes(
        &self,
        tenant_id: Option<String>,
    ) -> std::result::Result<
        Vec<crate::models::SandboxMetadata>,
        Box<dyn std::error::Error + Send + Sync>,
    > {
        self.inner.list_sandboxes(tenant_id).await
    }

    async fn update_sandbox_full(
        &self,
        id: &str,
        n: Option<String>,
        s: Option<String>,
        e: Option<String>,
    ) -> std::result::Result<(), Box<dyn StdError + Send + Sync>> {
        self.inner.update_sandbox_full(id, n, s, e).await
    }

    async fn delete_sandbox_metadata(
        &self,
        id: &str,
    ) -> std::result::Result<(), Box<dyn StdError + Send + Sync>> {
        self.inner.delete_sandbox_metadata(id).await
    }

    async fn get_sandbox_disk_usage(
        &self,
        id: &str,
    ) -> std::result::Result<u64, Box<dyn StdError + Send + Sync>> {
        self.inner.get_sandbox_disk_usage(id).await
    }

    async fn update_sandbox_stats(
        &self,
        id: &str,
        storage_mb: f64,
        vectors: i64,
        ai_requests: i64,
    ) -> std::result::Result<(), Box<dyn StdError + Send + Sync>> {
        self.inner
            .update_sandbox_stats(id, storage_mb, vectors, ai_requests)
            .await
    }
}

#[async_trait]
impl FileStore for CachedDb {
    async fn create_file_metadata(
        &self,
        filename: &str,
        original_name: &str,
        mime_type: &str,
        size: i64,
        user_id: Option<i64>,
    ) -> std::result::Result<i64, Box<dyn std::error::Error + Send + Sync>> {
        self.inner
            .create_file_metadata(filename, original_name, mime_type, size, user_id)
            .await
    }

    async fn list_files(
        &self,
        limit: i64,
        offset: i64,
    ) -> std::result::Result<Vec<models::StoredFile>, Box<dyn std::error::Error + Send + Sync>>
    {
        self.inner.list_files(limit, offset).await
    }

    async fn count_files(
        &self,
    ) -> std::result::Result<i64, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.count_files().await
    }

    async fn get_file_metadata(
        &self,
        id: i64,
    ) -> std::result::Result<Option<models::StoredFile>, Box<dyn std::error::Error + Send + Sync>>
    {
        self.inner.get_file_metadata(id).await
    }

    async fn get_file_by_filename(
        &self,
        filename: &str,
    ) -> std::result::Result<Option<models::StoredFile>, Box<dyn std::error::Error + Send + Sync>>
    {
        self.inner.get_file_by_filename(filename).await
    }

    async fn delete_file_metadata(
        &self,
        id: i64,
    ) -> std::result::Result<(), Box<dyn StdError + Send + Sync>> {
        self.inner.delete_file_metadata(id).await
    }
}

#[async_trait]
impl ConfigStore for CachedDb {
    async fn get_config(
        &self,
        key: &str,
    ) -> std::result::Result<Option<serde_json::Value>, Box<dyn std::error::Error + Send + Sync>>
    {
        self.inner.get_config(key).await
    }

    async fn set_config(
        &self,
        key: &str,
        value: &serde_json::Value,
        encrypted: bool,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.inner.set_config(key, value, encrypted).await
    }

    async fn list_configs(
        &self,
    ) -> std::result::Result<Vec<models::ConfigItem>, Box<dyn std::error::Error + Send + Sync>>
    {
        self.inner.list_configs().await
    }

    async fn delete_config(
        &self,
        key: &str,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.inner.delete_config(key).await
    }
}

#[async_trait]
impl AuditStore for CachedDb {
    async fn log_audit_event(
        &self,
        level: &str,
        message: &str,
        source: &str,
        meta: Option<serde_json::Value>,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.inner
            .log_audit_event(level, message, source, meta)
            .await
    }

    async fn list_audit_logs(
        &self,
    ) -> std::result::Result<Vec<serde_json::Value>, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.list_audit_logs().await
    }

    async fn log_system_event(
        &self,
        level: &str,
        target: &str,
        message: &str,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.inner.log_system_event(level, target, message).await
    }

    async fn list_paginated_logs(
        &self,
        log_type: &str,
        page: i64,
        per_page: i64,
        level: Option<String>,
        source: Option<String>,
        search: Option<String>,
    ) -> std::result::Result<(Vec<serde_json::Value>, i64), Box<dyn std::error::Error + Send + Sync>>
    {
        self.inner
            .list_paginated_logs(log_type, page, per_page, level, source, search)
            .await
    }
}

#[async_trait]
impl ApiKeyStore for CachedDb {
    async fn create_api_key(
        &self,
        name: &str,
        tenant_id: &str,
        issuer: &str,
        env_type: &str,
        roles: Vec<String>,
        bypass_cors: bool,
    ) -> std::result::Result<(String, ApiKey), Box<dyn std::error::Error + Send + Sync>> {
        self.inner
            .create_api_key(name, tenant_id, issuer, env_type, roles, bypass_cors)
            .await
    }

    async fn update_api_key(
        &self,
        id: i64,
        name: Option<String>,
        status: Option<String>,
        roles: Option<Vec<String>>,
        bypass_cors: Option<bool>,
    ) -> std::result::Result<(), Box<dyn StdError + Send + Sync>> {
        self.inner
            .update_api_key(id, name, status, roles, bypass_cors)
            .await
    }

    async fn list_api_keys(
        &self,
    ) -> std::result::Result<Vec<ApiKey>, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.list_api_keys().await
    }

    async fn delete_api_key(
        &self,
        id: i64,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.inner.delete_api_key(id).await
    }

    async fn verify_api_key(
        &self,
        tenant_id: &str,
        key_id: &str,
        secret: &str,
    ) -> std::result::Result<Option<ApiKey>, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.verify_api_key(tenant_id, key_id, secret).await
    }
}

#[async_trait]
impl AiActionStore for CachedDb {
    async fn list_ai_actions(
        &self,
    ) -> std::result::Result<Vec<ai_models::AiAction>, Box<dyn std::error::Error + Send + Sync>>
    {
        self.inner.list_ai_actions().await
    }

    async fn get_ai_action(
        &self,
        slug: &str,
    ) -> std::result::Result<Option<ai_models::AiAction>, Box<dyn std::error::Error + Send + Sync>>
    {
        self.inner.get_ai_action(slug).await
    }

    async fn create_ai_action(
        &self,
        action: ai_models::CreateActionReq,
    ) -> std::result::Result<i64, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.create_ai_action(action).await
    }

    async fn delete_ai_action(
        &self,
        id: i64,
    ) -> std::result::Result<(), Box<dyn StdError + Send + Sync>> {
        self.inner.delete_ai_action(id).await
    }
}

#[async_trait]
impl AiSessionStore for CachedDb {
    async fn create_ai_session(
        &self,
        session: &AiSession,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.inner.create_ai_session(session).await
    }

    async fn get_ai_session(
        &self,
        id: &str,
    ) -> std::result::Result<Option<AiSession>, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.get_ai_session(id).await
    }

    async fn update_ai_session(
        &self,
        session: &AiSession,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.inner.update_ai_session(session).await
    }

    async fn list_ai_sessions(
        &self,
    ) -> std::result::Result<Vec<AiSession>, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.list_ai_sessions().await
    }

    async fn delete_ai_session(
        &self,
        id: &str,
    ) -> std::result::Result<(), Box<dyn StdError + Send + Sync>> {
        self.inner.delete_ai_session(id).await
    }
}

#[async_trait]
impl PluginStore for CachedDb {
    async fn save_plugin(
        &self,
        plugin: &Plugin,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.inner.save_plugin(plugin).await
    }

    async fn list_plugins(
        &self,
    ) -> std::result::Result<Vec<Plugin>, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.list_plugins().await
    }
}

#[async_trait]
impl RelationStore for CachedDb {
    async fn create_relation(
        &self,
        oc: i64,
        oi: i64,
        tc: i64,
        ti: i64,
        rn: &str,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.inner.create_relation(oc, oi, tc, ti, rn).await
    }

    async fn delete_relation(
        &self,
        oc: i64,
        oi: i64,
        tc: i64,
        ti: i64,
        rn: &str,
    ) -> std::result::Result<(), Box<dyn StdError + Send + Sync>> {
        self.inner.delete_relation(oc, oi, tc, ti, rn).await
    }

    async fn get_related_ids(
        &self,
        oc: i64,
        oi: i64,
        rn: &str,
    ) -> std::result::Result<Vec<(i64, i64)>, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.get_related_ids(oc, oi, rn).await
    }

    async fn get_records_by_ids(
        &self,
        c: i64,
        i: &[i64],
    ) -> Result<Vec<Record>, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.get_records_by_ids(c, i).await
    }
}

#[async_trait]
impl ScriptStore for CachedDb {
    async fn list_scripts(
        &self,
    ) -> Result<Vec<crate::models::script::Script>, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.list_scripts().await
    }

    async fn create_script(
        &self,
        req: crate::models::script::CreateScriptReq,
    ) -> Result<i64, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.create_script(req).await
    }

    async fn delete_script(
        &self,
        id: i64,
    ) -> std::result::Result<(), Box<dyn StdError + Send + Sync>> {
        self.inner.delete_script(id).await
    }

    async fn get_script_by_name(
        &self,
        name: &str,
    ) -> Result<Option<crate::models::script::Script>, Box<dyn std::error::Error + Send + Sync>>
    {
        self.inner.get_script_by_name(name).await
    }

    async fn get_scripts_by_trigger(
        &self,
        trigger: &str,
    ) -> Result<Vec<crate::models::script::Script>, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.get_scripts_by_trigger(trigger).await
    }
}

#[async_trait]
impl TemplateStore for CachedDb {
    async fn list_templates(
        &self,
    ) -> Result<Vec<models::Template>, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.list_templates().await
    }

    async fn get_template_by_slug(
        &self,
        slug: &str,
    ) -> Result<Option<models::Template>, Box<dyn std::error::Error + Send + Sync>> {
        if let Some(cached) = self.template_cache.get(slug).await {
            return Ok(Some((*cached).clone()));
        }

        let result = self.inner.get_template_by_slug(slug).await?;
        if let Some(tmpl) = &result {
            self.template_cache
                .insert(slug.to_string(), Arc::new(tmpl.clone()))
                .await;
        }
        Ok(result)
    }

    async fn create_template(
        &self,
        req: models::CreateTemplateReq,
    ) -> Result<i64, Box<dyn std::error::Error + Send + Sync>> {
        let slug = req.slug.clone();
        let id = self.inner.create_template(req).await?;
        self.template_cache.invalidate(&slug).await;
        Ok(id)
    }

    async fn update_template(
        &self,
        id: i64,
        content: String,
        script_id: Option<i64>,
    ) -> std::result::Result<(), Box<dyn StdError + Send + Sync>> {
        self.inner.update_template(id, content, script_id).await?;
        self.template_cache.invalidate_all();
        Ok(())
    }

    async fn delete_template(
        &self,
        id: i64,
    ) -> std::result::Result<(), Box<dyn StdError + Send + Sync>> {
        self.inner.delete_template(id).await?;
        self.template_cache.invalidate_all();
        Ok(())
    }
}

#[async_trait]
impl DashboardStore for CachedDb {
    async fn get_dashboard_stats(
        &self,
    ) -> Result<crate::models::DashboardData, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.get_dashboard_stats().await
    }
}

#[async_trait]
impl VectorStore for CachedDb {
    async fn save_vector(
        &self,
        collection_id: i64,
        record_id: i64,
        field_name: &str,
        vector: Vec<f32>,
        model: &str,
    ) -> std::result::Result<(), Box<dyn StdError + Send + Sync>> {
        self.inner
            .save_vector(collection_id, record_id, field_name, vector, model)
            .await
    }

    async fn has_vector(
        &self,
        collection_id: i64,
        record_id: i64,
        field_name: &str,
        model: &str,
    ) -> std::result::Result<bool, Box<dyn StdError + Send + Sync>> {
        self.inner
            .has_vector(collection_id, record_id, field_name, model)
            .await
    }

    async fn get_record_vectors(
        &self,
        collection_id: i64,
        record_id: i64,
    ) -> std::result::Result<Vec<models::VectorRecord>, Box<dyn StdError + Send + Sync>> {
        self.inner
            .get_record_vectors(collection_id, record_id)
            .await
    }

    async fn get_vectors_for_collection(
        &self,
        collection_id: i64,
        model: &str,
        limit: i64,
        offset: i64,
    ) -> std::result::Result<Vec<(i64, String, Vec<f32>)>, Box<dyn StdError + Send + Sync>> {
        self.inner
            .get_vectors_for_collection(collection_id, model, limit, offset)
            .await
    }

    async fn search_vector(
        &self,
        collection_id: i64,
        field: &str,
        vector: Vec<f32>,
        limit: usize,
    ) -> std::result::Result<Vec<(Record, f32)>, Box<dyn StdError + Send + Sync>> {
        self.inner
            .search_vector(collection_id, field, vector, limit)
            .await
    }

    async fn flush_vectors_by_model(
        &self,
        model: &str,
    ) -> std::result::Result<usize, Box<dyn StdError + Send + Sync>> {
        self.inner.flush_vectors_by_model(model).await
    }
}

#[async_trait]
impl QueryEngineStore for CachedDb {
    async fn query_engine(
        &self,
        query: crate::query::ApexQuery,
    ) -> std::result::Result<serde_json::Value, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.query_engine(query).await
    }

    async fn query_engine_with_mode(
        &self,
        query: serde_json::Value,
        mode: crate::query::QueryExecMode,
    ) -> std::result::Result<serde_json::Value, Box<dyn std::error::Error + Send + Sync>> {
        self.inner.query_engine_with_mode(query, mode).await
    }
}

#[async_trait]
impl ConnectionStore for CachedDb {
    async fn reload_connections(
        &self,
    ) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.inner.reload_connections().await?;
        self.collection_cache.invalidate_all();
        self.record_cache.invalidate_all();
        self.template_cache.invalidate_all();
        Ok(())
    }
}

#[async_trait]
impl Db for CachedDb {}
