use std::collections::HashMap;

use actix_cloud_extra::{
    HyUuid,
    api::{Condition, PaginationParam},
};
use anyhow::Result;
use sea_orm::{ConnectionTrait, DbErr, Order, SqlErr, prelude::*, sea_query::ExprTrait};

use super::{MAX_LEN, UpstreamMcpTestResult, schema};
use crate::core::{
    entity::upstream_mcps::{self, Headers, McpTools},
    ilike_id, ilike_query, ilike_term, json_key_term_expr,
    upstream_mcp::{
        UpstreamMcpCreateReqData, UpstreamMcpListQuery, UpstreamMcpUpdateReqData,
        repo::UpstreamMcpRepo,
    },
};

#[derive(Debug, thiserror::Error)]
pub enum UpstreamMcpServiceError {
    #[error("upstream MCP not found")]
    NotFound,
    #[error("upstream MCP name already exists")]
    NameExists,
    #[error("invalid upstream MCP URL: {0}")]
    InvalidUrl(String),
    #[error("invalid upstream MCP headers: {0}")]
    InvalidHeaders(String),
    #[error("invalid upstream MCP tools: {0}")]
    InvalidTools(String),
    #[error("failed to fetch upstream MCP tools: {0}")]
    SchemaFailed(String),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

impl UpstreamMcpServiceError {
    /// Map an error returned while updating an existing row: a missing row
    /// means it was deleted concurrently.
    fn from_update_err(e: DbErr) -> Self {
        match e {
            DbErr::RecordNotUpdated => Self::NotFound,
            e => Self::Other(e.into()),
        }
    }
}

pub struct UpstreamMcpService<'a, C>
where
    C: ConnectionTrait,
{
    db: &'a C,
}

impl<'a, C> UpstreamMcpService<'a, C>
where
    C: ConnectionTrait,
{
    pub fn new(db: &'a C) -> Self {
        Self { db }
    }

    /// List upstream MCPs, newest first by default; `q` matches names, ids and
    /// tool names, `enable` filters, and `sort` accepts `created_at`/`name`.
    pub async fn list(
        &self,
        filter: UpstreamMcpListQuery,
        page: PaginationParam,
    ) -> Result<(Vec<upstream_mcps::Model>, u64), UpstreamMcpServiceError> {
        let cond = list_condition(filter).add_page(page);
        Ok(UpstreamMcpRepo::find(self.db, cond)
            .await
            .map_err(anyhow::Error::from)?)
    }

    pub async fn get(&self, id: HyUuid) -> Result<upstream_mcps::Model, UpstreamMcpServiceError> {
        UpstreamMcpRepo::find_by_id(self.db, &id)
            .await
            .map_err(anyhow::Error::from)?
            .ok_or(UpstreamMcpServiceError::NotFound)
    }

    /// Look up an upstream MCP by its unique name.
    pub async fn get_by_name(
        &self,
        name: &str,
    ) -> Result<upstream_mcps::Model, UpstreamMcpServiceError> {
        UpstreamMcpRepo::find_by_name(self.db, name)
            .await
            .map_err(anyhow::Error::from)?
            .ok_or(UpstreamMcpServiceError::NotFound)
    }

    pub async fn find_many(
        &self,
        ids: &[HyUuid],
    ) -> Result<Vec<upstream_mcps::Model>, UpstreamMcpServiceError> {
        Ok(UpstreamMcpRepo::find_many(self.db, ids)
            .await
            .map_err(anyhow::Error::from)?)
    }

    pub async fn find_names(
        &self,
        ids: &[HyUuid],
    ) -> Result<Vec<(HyUuid, String)>, UpstreamMcpServiceError> {
        Ok(UpstreamMcpRepo::find_names(self.db, ids)
            .await
            .map_err(anyhow::Error::from)?)
    }

    pub async fn create(
        &self,
        data: UpstreamMcpCreateReqData,
    ) -> Result<upstream_mcps::Model, UpstreamMcpServiceError> {
        validate_url(&data.url)?;
        validate_headers(&data.headers)?;
        validate_tools(&data.tools)?;
        match UpstreamMcpRepo::create(self.db, data).await {
            Ok(mcp) => Ok(mcp),
            // `name` is the only unique column.
            Err(e) if matches!(e.sql_err(), Some(SqlErr::UniqueConstraintViolation(_))) => {
                Err(UpstreamMcpServiceError::NameExists)
            }
            Err(e) => Err(UpstreamMcpServiceError::Other(e.into())),
        }
    }

    /// Update the provided fields of upstream MCP `id`; `tools` replaces the
    /// whole tool map and revokes grants to removed tools.
    pub async fn update(
        &self,
        id: HyUuid,
        data: UpstreamMcpUpdateReqData,
    ) -> Result<upstream_mcps::Model, UpstreamMcpServiceError> {
        if data.is_noop() {
            return self.get(id).await;
        }
        if let Some(url) = &data.url {
            validate_url(url)?;
        }
        if let Some(headers) = &data.headers {
            validate_headers(headers)?;
        }
        if let Some(tools) = &data.tools {
            validate_tools(tools)?;
        }
        let tools_changed = data.tools.is_some();
        let mcp = match UpstreamMcpRepo::update(self.db, id, data).await {
            Ok(mcp) => mcp,
            // The only unique column PATCH can change is `name`.
            Err(e) if matches!(e.sql_err(), Some(SqlErr::UniqueConstraintViolation(_))) => {
                return Err(UpstreamMcpServiceError::NameExists);
            }
            Err(e) => return Err(UpstreamMcpServiceError::from_update_err(e)),
        };
        if tools_changed {
            crate::core::virtual_key::prune_mcp_tool_grants(self.db, id, &mcp.tools).await?;
        }
        Ok(mcp)
    }

    /// Record a forwarding failure when no concrete error is stored yet.
    pub async fn set_first_error(
        &self,
        id: HyUuid,
        error: String,
    ) -> Result<Option<upstream_mcps::Model>, UpstreamMcpServiceError> {
        UpstreamMcpRepo::set_first_error(self.db, id, error)
            .await
            .map_err(UpstreamMcpServiceError::from_update_err)
    }

    /// Clear a previously recorded forwarding error.
    pub async fn clear_error(
        &self,
        id: HyUuid,
    ) -> Result<Option<upstream_mcps::Model>, UpstreamMcpServiceError> {
        UpstreamMcpRepo::clear_error(self.db, id)
            .await
            .map_err(UpstreamMcpServiceError::from_update_err)
    }

    /// Fetch the upstream tools and compare them with the stored schema,
    /// storing the failure reason in `last_error`.
    pub async fn test(
        &self,
        id: HyUuid,
    ) -> Result<(upstream_mcps::Model, UpstreamMcpTestResult), UpstreamMcpServiceError> {
        let upstream = self.get(id).await?;
        let error = match schema::fetch_tools_for(&upstream).await {
            Ok(tools) if tools == upstream.tools => None,
            Ok(_) => Some("tool schema differs from the stored schema".to_owned()),
            Err(err) => Some(err.to_string()),
        };
        let upstream = UpstreamMcpRepo::update_last_error(self.db, id, error.clone())
            .await
            .map_err(UpstreamMcpServiceError::from_update_err)?;
        Ok((upstream, UpstreamMcpTestResult { error }))
    }

    pub async fn delete(
        &self,
        id: HyUuid,
    ) -> Result<upstream_mcps::Model, UpstreamMcpServiceError> {
        let model = UpstreamMcpRepo::delete(self.db, id)
            .await
            .map_err(anyhow::Error::from)?;
        model.ok_or(UpstreamMcpServiceError::NotFound)
    }

    pub async fn delete_many(&self, ids: &[HyUuid]) -> Result<u64, UpstreamMcpServiceError> {
        Ok(UpstreamMcpRepo::delete_many(self.db, ids)
            .await
            .map_err(anyhow::Error::from)?)
    }
}

/// Build the filter and sort condition shared by the list endpoint.
/// `q` matches names, ids and tool names.
fn list_condition(filter: UpstreamMcpListQuery) -> Condition {
    let UpstreamMcpListQuery { q, enable, sort } = filter;
    let cond = Condition::new_all()
        .add_option(q.as_ref().and_then(|q| {
            ilike_query(q, |term| {
                ilike_term(&upstream_mcps::Column::Name, term)
                    .or(json_key_term_expr(&upstream_mcps::Column::Tools, term))
                    .or(ilike_id(&upstream_mcps::Column::Id, term))
            })
        }))
        .add_option(enable.map(|enable| upstream_mcps::Column::Enable.is_in(enable)))
        .parse_sort_option(
            &sort,
            vec![
                upstream_mcps::Column::CreatedAt.into(),
                upstream_mcps::Column::Name.into(),
            ],
        );
    // Keep the default order when no valid sort was requested.
    if cond.order.is_empty() {
        cond.add_sort(upstream_mcps::Column::CreatedAt.into_expr(), Order::Desc)
    } else {
        cond
    }
}

/// Validate that `url` is an absolute HTTP(S) URL.
pub(super) fn validate_url(url: &str) -> Result<(), UpstreamMcpServiceError> {
    if url.trim().is_empty() {
        return Err(UpstreamMcpServiceError::InvalidUrl(
            "url must not be empty".to_owned(),
        ));
    }
    let parsed = reqwest::Url::parse(url)
        .map_err(|err| UpstreamMcpServiceError::InvalidUrl(err.to_string()))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(UpstreamMcpServiceError::InvalidUrl(
            "url must use the http or https scheme".to_owned(),
        ));
    }
    if parsed.host_str().is_none() {
        return Err(UpstreamMcpServiceError::InvalidUrl(
            "url must contain a host".to_owned(),
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(UpstreamMcpServiceError::InvalidUrl(
            "url must not contain credentials; configure them in headers".to_owned(),
        ));
    }
    Ok(())
}

/// Parse configured headers into the map expected by `reqwest`/rmcp.
pub(crate) fn header_map(
    headers: &Headers,
) -> Result<
    HashMap<reqwest::header::HeaderName, reqwest::header::HeaderValue>,
    UpstreamMcpServiceError,
> {
    let mut map = HashMap::new();
    for (name, value) in &headers.0 {
        let name = reqwest::header::HeaderName::from_bytes(name.as_bytes()).map_err(|_| {
            UpstreamMcpServiceError::InvalidHeaders(format!("invalid header name `{name}`"))
        })?;
        let value = reqwest::header::HeaderValue::from_bytes(value.as_bytes()).map_err(|_| {
            UpstreamMcpServiceError::InvalidHeaders(format!("invalid value for header `{name}`"))
        })?;
        map.insert(name, value);
    }
    Ok(map)
}

/// Validate header names and values accepted by `reqwest`.
pub(super) fn validate_headers(headers: &Headers) -> Result<(), UpstreamMcpServiceError> {
    header_map(headers).map(drop)
}

/// Validate tool names and input schemas supplied by the frontend.
pub(super) fn validate_tools(tools: &McpTools) -> Result<(), UpstreamMcpServiceError> {
    for (name, tool) in &tools.0 {
        if name.trim().is_empty() {
            return Err(UpstreamMcpServiceError::InvalidTools(
                "tool name must not be empty".to_owned(),
            ));
        }
        if name.chars().count() > MAX_LEN as usize {
            return Err(UpstreamMcpServiceError::InvalidTools(format!(
                "tool name `{name}` is too long"
            )));
        }
        if let Some(schema) = &tool.input_schema
            && !schema.is_object()
        {
            return Err(UpstreamMcpServiceError::InvalidTools(format!(
                "input schema of tool `{name}` must be a JSON object"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use sea_orm::sea_query::{Alias, PostgresQueryBuilder, Query};

    use super::*;
    use crate::core::entity::upstream_mcps::McpTool;

    #[test]
    fn list_condition_matches_names_tool_names_and_ids() {
        let cond = list_condition(UpstreamMcpListQuery {
            q: Some("abc+def".to_owned()),
            enable: None,
            sort: None,
        });
        let (sql, _) = Query::select()
            .column(Alias::new("name"))
            .from(Alias::new("t"))
            .cond_where(cond.cond)
            .build(PostgresQueryBuilder);
        assert_eq!(sql.matches("ILIKE").count(), 6, "{sql}");
        assert_eq!(sql.matches("jsonb_object_keys").count(), 2, "{sql}");
        assert!(sql.contains("CAST"), "{sql}");
    }

    #[test]
    fn list_condition_filters_enable() {
        let cond = list_condition(UpstreamMcpListQuery {
            q: None,
            enable: Some(vec![true]),
            sort: None,
        });
        let (sql, values) = Query::select()
            .column(Alias::new("name"))
            .from(Alias::new("t"))
            .cond_where(cond.cond)
            .build(PostgresQueryBuilder);
        assert!(sql.contains(r#""enable" IN"#), "{sql}");
        assert_eq!(values.0.len(), 1);
    }

    #[test]
    fn validates_urls() {
        assert!(validate_url("https://mcp.example/sse").is_ok());
        assert!(validate_url("http://127.0.0.1:8080/mcp").is_ok());
        assert!(validate_url("").is_err());
        assert!(validate_url("mcp.example").is_err());
        assert!(validate_url("ftp://mcp.example").is_err());
        assert!(validate_url("https://").is_err());
        assert!(validate_url("https://user:pass@mcp.example").is_err());
    }

    #[test]
    fn validates_headers() {
        let mut headers = Headers::default();
        headers
            .0
            .insert("Authorization".to_owned(), "Bearer token".to_owned());
        assert!(validate_headers(&headers).is_ok());

        headers
            .0
            .insert("Bad Header".to_owned(), "value".to_owned());
        assert!(validate_headers(&headers).is_err());

        headers.0.remove("Bad Header");
        headers.0.insert("X-Test".to_owned(), "a\r\nb".to_owned());
        assert!(validate_headers(&headers).is_err());
    }

    #[test]
    fn validates_tools() {
        let tools = McpTools(BTreeMap::from([(
            "read_file".to_owned(),
            McpTool {
                input_schema: Some(serde_json::json!({"type": "object"})),
                ..Default::default()
            },
        )]));
        assert!(validate_tools(&tools).is_ok());

        let tools = McpTools(BTreeMap::from([("".to_owned(), McpTool::default())]));
        assert!(validate_tools(&tools).is_err());

        let tools = McpTools(BTreeMap::from([(
            "read_file".to_owned(),
            McpTool {
                input_schema: Some(serde_json::json!("not an object")),
                ..Default::default()
            },
        )]));
        assert!(validate_tools(&tools).is_err());
    }
}
