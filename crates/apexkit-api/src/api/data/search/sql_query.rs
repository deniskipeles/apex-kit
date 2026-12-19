use crate::utils::resolve_collection_by_id_or_name;
use crate::{AppError, AppState, BaseUrl, DatabaseConnection, IdPath};
use apexkit_core::query::{MAX_PAYLOAD_BYTES, QueryExecMode};
use apexkit_core::{auth::Claims, realtime::EventScope};
use axum::{
    Extension,
    extract::{Json, Path, State},
};
use serde::Deserialize;
use serde_json::Value;
use utoipa::ToSchema;

// DTO kept for the OpenAPI document. The handlers accept raw JSON so a payload
// can be either a v1 query or a v2 query.
#[derive(Deserialize, ToSchema)]
pub struct AdvancedQueryRequest {
    pub from: Option<String>,
    pub select: Option<Vec<serde_json::Value>>,
    pub filter: Option<serde_json::Value>,
    pub group_by: Option<Vec<String>>,
    pub sort: Option<String>,
    pub limit: Option<u64>,
    pub offset: Option<u64>,
    pub system: Option<bool>,
    pub pipeline: Option<Vec<serde_json::Value>>,
}

/// `@raw` is a QuickJS-only escape hatch. It is rejected here as well as in the
/// compiler so a payload can never depend on compiler ordering for its answer.
fn contains_raw(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.contains_key("@raw") || map.values().any(contains_raw),
        Value::Array(items) => items.iter().any(contains_raw),
        _ => false,
    }
}

fn map_query_error(error: Box<dyn std::error::Error + Send + Sync>) -> AppError {
    let message = error.to_string();
    if let Some(rest) = message.strip_prefix("FORBIDDEN: ") {
        AppError::Forbidden(rest.to_string())
    } else if let Some(rest) = message.strip_prefix("BAD_REQUEST: ") {
        AppError::JsonError(rest.to_string())
    } else {
        AppError::UnknownError(message)
    }
}

fn parse_payload(body: &[u8]) -> Result<Value, AppError> {
    if body.len() > MAX_PAYLOAD_BYTES {
        return Err(AppError::JsonError(format!(
            "Query payload exceeds the {} byte limit",
            MAX_PAYLOAD_BYTES
        )));
    }

    let payload: Value = serde_json::from_slice(body)
        .map_err(|e| AppError::JsonError(format!("Invalid query payload: {e}")))?;

    if !payload.is_object() {
        return Err(AppError::JsonError(
            "Query payload must be a JSON object".to_string(),
        ));
    }

    if contains_raw(&payload) {
        return Err(AppError::Forbidden(
            "@raw is only permitted inside server-side QuickJS scripts".to_string(),
        ));
    }

    Ok(payload)
}

/// General-purpose query endpoint: `POST /api/v1/query`.
#[utoipa::path(
    post,
    path = "/api/v1/query",
    request_body = AdvancedQueryRequest,
    responses((status = 200, body = Vec<serde_json::Value>))
)]
pub async fn general_query_handler(
    auth: Option<Extension<Claims>>,
    DatabaseConnection(db): DatabaseConnection,
    State(_state): State<AppState>,
    BaseUrl(_base_url): BaseUrl,
    _scope: Option<Extension<EventScope>>,
    body: axum::body::Bytes,
) -> Result<Json<Value>, AppError> {
    let claims = auth.map(|Extension(c)| c);
    let payload = parse_payload(&body)?;

    if payload.get("collection").is_none()
        && payload.get("from").is_none()
        && payload.get("queries").is_none()
    {
        return Err(AppError::JsonError(
            "Query requires 'collection' (or 'queries' with a @ref source)".to_string(),
        ));
    }

    let result = db
        .query_engine_with_mode(payload, QueryExecMode::HttpApi { claims })
        .await
        .map_err(map_query_error)?;

    Ok(Json(result))
}

/// Legacy per-collection wrapper: `POST /api/v1/collections/{id}/query`.
///
/// The collection in the path becomes the default source, so v1 payloads that
/// omit `from` keep working.
#[utoipa::path(
    post,
    path = "/api/v1/collections/{id}/query",
    request_body = AdvancedQueryRequest,
    params(IdPath),
    responses((status = 200, body = Vec<serde_json::Value>))
)]
pub async fn query_records_handler(
    auth: Option<Extension<Claims>>,
    DatabaseConnection(db): DatabaseConnection,
    State(_state): State<AppState>,
    BaseUrl(_base_url): BaseUrl,
    _scope: Option<Extension<EventScope>>,
    Path(path): Path<IdPath>,
    Json(payload): Json<Value>,
) -> Result<Json<Value>, AppError> {
    let claims = auth.map(|Extension(c)| c);
    let collection = resolve_collection_by_id_or_name(&db, &path.id).await?;

    let mut payload = payload;
    // Inject the source under the key the payload's own dialect understands:
    // adding `collection` to a v1 payload would silently switch it to the v2
    // compiler.
    let is_v2 = apexkit_core::query::is_v2_query(&payload);
    if let Some(map) = payload.as_object_mut()
        && !map.contains_key("collection")
        && !map.contains_key("from")
    {
        let key = if is_v2 { "collection" } else { "from" };
        map.insert(key.to_string(), Value::String(collection.name.clone()));
    }

    if contains_raw(&payload) {
        return Err(AppError::Forbidden(
            "@raw is only permitted inside server-side QuickJS scripts".to_string(),
        ));
    }

    let result = db
        .query_engine_with_mode(payload, QueryExecMode::HttpApi { claims })
        .await
        .map_err(map_query_error)?;

    Ok(Json(result))
}
