use super::ApexKit;
use crate::database::traits::{CollectionStore, QueryEngineStore};
use crate::query::{ApexQuery, QueryExecMode, QueryProcessor, V2Compiler, V2Query};
use async_trait::async_trait;
use serde_json::Value;

type BoxError = Box<dyn std::error::Error + Send + Sync>;

fn box_err(message: String) -> BoxError {
    Box::new(std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        message,
    ))
}

fn value_to_json(value: rusqlite::types::ValueRef<'_>) -> Value {
    match value {
        rusqlite::types::ValueRef::Integer(int) => serde_json::json!(int),
        rusqlite::types::ValueRef::Real(real) => serde_json::json!(real),
        rusqlite::types::ValueRef::Text(bytes) => {
            let text = std::str::from_utf8(bytes).unwrap_or("");
            if (text.starts_with('{') && text.ends_with('}'))
                || (text.starts_with('[') && text.ends_with(']'))
            {
                serde_json::from_str(text).unwrap_or_else(|_| serde_json::json!(text))
            } else {
                serde_json::json!(text)
            }
        }
        rusqlite::types::ValueRef::Blob(bytes) => serde_json::json!(crate::utils::to_hex(bytes)),
        rusqlite::types::ValueRef::Null => Value::Null,
    }
}

fn collect_rows(names: &[String], mut rows: rusqlite::Rows<'_>) -> rusqlite::Result<Vec<Value>> {
    let mut results = Vec::new();
    while let Some(row) = rows.next()? {
        let mut map = serde_json::Map::new();
        for (index, name) in names.iter().enumerate() {
            map.insert(name.clone(), value_to_json(row.get_ref(index)?));
        }
        results.push(Value::Object(map));
    }
    Ok(results)
}

#[async_trait]
impl QueryEngineStore for ApexKit {
    async fn query_engine(&self, query: ApexQuery) -> Result<Value, BoxError> {
        let (sql, params, pipeline) = crate::query::QueryBuilder::build(&query, self)
            .await
            .map_err(box_err)?;

        let rows = {
            let conn = self.get_data_read().await;
            let mut stmt = conn.prepare(&sql)?;
            let names: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
            collect_rows(&names, stmt.query(rusqlite::params_from_iter(params))?)?
        };

        if pipeline.is_empty() {
            return Ok(Value::Array(rows));
        }
        Ok(Value::Array(
            QueryProcessor::process(rows, pipeline).map_err(box_err)?,
        ))
    }

    async fn query_engine_with_mode(
        &self,
        query: Value,
        mode: QueryExecMode,
    ) -> Result<Value, BoxError> {
        if crate::query::is_v2_query(&query) {
            let parsed: V2Query =
                serde_json::from_value(query).map_err(|e| box_err(e.to_string()))?;
            let compiled = V2Compiler::compile(self, &mode, &parsed)
                .await
                .map_err(box_err)?;

            let rows = {
                let conn = self.get_data_read().await;
                let mut stmt = conn.prepare(&compiled.sql)?;
                // `$db.query` is a read path. A prepared statement that mutates
                // means a buggy or hostile script, so refuse it before running.
                if mode.allow_raw() && !stmt.readonly() {
                    return Err(box_err("@raw must be a read-only statement".to_string()));
                }
                let names: Vec<String> =
                    stmt.column_names().iter().map(|s| s.to_string()).collect();
                let bound: Vec<(&str, &dyn rusqlite::ToSql)> = compiled
                    .params
                    .iter()
                    .map(|(name, value)| (name.as_str(), value as &dyn rusqlite::ToSql))
                    .collect();
                collect_rows(&names, stmt.query(bound.as_slice())?)?
            };

            if compiled.pipeline.is_empty() {
                return Ok(Value::Array(rows));
            }
            return Ok(Value::Array(
                QueryProcessor::process(rows, compiled.pipeline).map_err(box_err)?,
            ));
        }

        // v1 payload: keep the historical path, compiling the read policy here so
        // every caller gets row-level security without repeating the setup.
        let mut apex: ApexQuery =
            serde_json::from_value(query).map_err(|e| box_err(e.to_string()))?;
        if apex.rls_sql.is_none()
            && !mode.bypass_rls()
            && !apex.system
            && !apex.from.starts_with('_')
        {
            let collections = self.list_collections().await?;
            if let Some(collection) = collections.iter().find(|c| c.name == apex.from) {
                let policy = collection
                    .schema
                    .as_ref()
                    .map(|schema| schema.policies.read.clone())
                    .unwrap_or_else(|| "public".to_string());
                let rls = crate::auth::policies::compile_to_sql_aliased(
                    &policy,
                    mode.claims(),
                    None,
                    None,
                    Some(self as &dyn crate::Db),
                )
                .await
                .map_err(box_err)?;
                apex.rls_sql = Some(rls);
            }
        }

        self.query_engine(apex).await
    }
}
