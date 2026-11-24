use actix_cloud::utils::is_default;
use actix_cloud_extra::{
    HyUuid,
    api::{Condition, PaginationParam},
};
use anyhow::Result;
use rig::{AgentBuilder, providers::openai::OpenAIConfig};
use sea_orm::{ConnectionTrait, DbErr, Order, SqlErr, prelude::*, sea_query::ExprTrait};

use crate::core::{
    entity::upstream_llms,
    gateway::{error_chain, upstream_client},
    ilike_query, ilike_term, json_key_term_expr,
    upstream_llm::{
        TEST_ANTHROPIC_VERSION, TEST_EXPECTED, TEST_MAX_TOKENS, UpstreamLlmCreateReqData,
        UpstreamLlmListQuery, UpstreamLlmUpdateReqData, repo::UpstreamLlmRepo,
    },
};

#[derive(Debug, thiserror::Error)]
pub enum UpstreamLlmServiceError {
    #[error("upstream LLM not found")]
    NotFound,
    #[error("upstream LLM name already exists")]
    NameExists,
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

impl UpstreamLlmServiceError {
    /// Map an error returned while updating an existing row: a missing row
    /// means it was deleted concurrently.
    fn from_update_err(e: DbErr) -> Self {
        match e {
            DbErr::RecordNotUpdated => Self::NotFound,
            e => Self::Other(e.into()),
        }
    }
}

pub struct UpstreamLlmService<'a, C>
where
    C: ConnectionTrait,
{
    db: &'a C,
}

impl<'a, C> UpstreamLlmService<'a, C>
where
    C: ConnectionTrait,
{
    pub fn new(db: &'a C) -> Self {
        Self { db }
    }

    /// List upstream LLMs, newest first by default, one page at a time.
    ///
    /// When `q` is set, only upstreams whose name or one of whose model ids
    /// matches it case-insensitively are kept. When `provider` is set, only
    /// upstreams with a matching provider are kept. When `enable` is set, only
    /// whose enable state is in the list are kept. `sort` accepts
    /// `created_at`/`+created_at` (ascending) or `-created_at` (descending);
    /// unknown values are ignored.
    pub async fn list(
        &self,
        filter: UpstreamLlmListQuery,
        page: PaginationParam,
    ) -> Result<(Vec<upstream_llms::Model>, u64), UpstreamLlmServiceError> {
        let UpstreamLlmListQuery {
            q,
            provider,
            enable,
            sort,
        } = filter;
        let cond = Condition::new_all()
            .add_option(q.as_ref().and_then(|q| {
                ilike_query(q, |term| {
                    ilike_term(&upstream_llms::Column::Name, term).or(json_key_term_expr(
                        &upstream_llms::Column::ModelSchema,
                        term,
                    ))
                })
            }))
            .add_option(provider.map(|provider| upstream_llms::Column::Provider.is_in(provider)))
            .add_option(enable.map(|enable| upstream_llms::Column::Enable.is_in(enable)))
            .parse_sort_option(&sort, vec![upstream_llms::Column::CreatedAt.into()]);
        // Keep the default order when no valid sort was requested.
        let cond = if cond.order.is_empty() {
            cond.add_sort(upstream_llms::Column::CreatedAt.into_expr(), Order::Desc)
        } else {
            cond
        };
        let cond = cond.add_page(page);
        Ok(UpstreamLlmRepo::find(self.db, cond)
            .await
            .map_err(anyhow::Error::from)?)
    }

    /// Get upstream LLM `id`, return the model.
    pub async fn get(&self, id: HyUuid) -> Result<upstream_llms::Model, UpstreamLlmServiceError> {
        UpstreamLlmRepo::find_by_id(self.db, &id)
            .await
            .map_err(anyhow::Error::from)?
            .ok_or(UpstreamLlmServiceError::NotFound)
    }

    /// Find upstream LLM `name`, return the model.
    pub async fn find_by_name(
        &self,
        name: &str,
    ) -> Result<Option<upstream_llms::Model>, UpstreamLlmServiceError> {
        Ok(UpstreamLlmRepo::find_by_name(self.db, name).await?)
    }

    /// Create an upstream LLM from `data`; the new upstream is enabled.
    pub async fn create(
        &self,
        data: UpstreamLlmCreateReqData,
    ) -> Result<upstream_llms::Model, UpstreamLlmServiceError> {
        match UpstreamLlmRepo::create(self.db, data).await {
            Ok(upstream) => Ok(upstream),
            // `name` is the only unique column.
            Err(e) if matches!(e.sql_err(), Some(SqlErr::UniqueConstraintViolation(_))) => {
                Err(UpstreamLlmServiceError::NameExists)
            }
            Err(e) => Err(UpstreamLlmServiceError::Other(e.into())),
        }
    }

    /// Update the provided fields of upstream LLM `id`, return the updated
    /// model. An empty payload returns the current model unchanged.
    pub async fn update(
        &self,
        id: HyUuid,
        data: UpstreamLlmUpdateReqData,
    ) -> Result<upstream_llms::Model, UpstreamLlmServiceError> {
        if is_default(&data) {
            return self.get(id).await;
        }
        match UpstreamLlmRepo::update(self.db, id, data).await {
            Ok(upstream) => Ok(upstream),
            // The only unique column PATCH can change is `name`.
            Err(e) if matches!(e.sql_err(), Some(SqlErr::UniqueConstraintViolation(_))) => {
                Err(UpstreamLlmServiceError::NameExists)
            }
            Err(e) => Err(UpstreamLlmServiceError::from_update_err(e)),
        }
    }

    /// Test upstream LLM `id` with `model` by sending the test prompt, store
    /// the outcome in `last_error` (`None` on success), and return the updated
    /// model.
    pub async fn test(
        &self,
        id: HyUuid,
        model: String,
    ) -> Result<upstream_llms::Model, UpstreamLlmServiceError> {
        let upstream = self.get(id).await?;
        let last_error = test_upstream(upstream, model).await;
        UpstreamLlmRepo::update_last_error(self.db, id, last_error)
            .await
            .map_err(UpstreamLlmServiceError::from_update_err)
    }

    /// Store `last_error` of upstream LLM `id` without touching the route
    /// cache, and return the updated model.
    pub async fn set_last_error(
        &self,
        id: HyUuid,
        last_error: Option<String>,
    ) -> Result<upstream_llms::Model, UpstreamLlmServiceError> {
        UpstreamLlmRepo::update_last_error(self.db, id, last_error)
            .await
            .map_err(UpstreamLlmServiceError::from_update_err)
    }

    /// Delete upstream LLM `id`, return the deleted model.
    pub async fn delete(
        &self,
        id: HyUuid,
    ) -> Result<upstream_llms::Model, UpstreamLlmServiceError> {
        let model = UpstreamLlmRepo::delete(self.db, id)
            .await
            .map_err(anyhow::Error::from)?;
        model.ok_or(UpstreamLlmServiceError::NotFound)
    }

    /// Delete every upstream LLM in `ids`, return the deleted models.
    /// Missing ids are ignored.
    pub async fn delete_many(
        &self,
        ids: &[HyUuid],
    ) -> Result<Vec<upstream_llms::Model>, UpstreamLlmServiceError> {
        Ok(UpstreamLlmRepo::delete_many(self.db, ids)
            .await
            .map_err(anyhow::Error::from)?)
    }
}

/// Send the test prompt to `upstream` using `model`. Return `None` when it
/// answers exactly [`TEST_EXPECTED`], or the failure reason otherwise.
async fn test_upstream(upstream: upstream_llms::Model, model: String) -> Option<String> {
    let upstream_llms::Model {
        provider,
        base_url,
        api_key,
        idle_timeout,
        timeout,
        ..
    } = upstream;
    let prompt = format!("Please answer {TEST_EXPECTED} directly.");
    let output = match provider {
        upstream_llms::Provider::OpenAI => test_openai(&base_url, &api_key, &model, &prompt).await,
        upstream_llms::Provider::Anthropic => {
            test_anthropic(&base_url, &api_key, &model, idle_timeout, timeout, &prompt).await
        }
    };
    match output {
        Ok(output) => {
            let output = output.trim();
            (output != TEST_EXPECTED).then(|| format!("Expect {TEST_EXPECTED}, got {output}"))
        }
        Err(err) => Some(err),
    }
}

/// Test an OpenAI-compatible upstream through rig.
async fn test_openai(
    base_url: &str,
    api_key: &str,
    model: &str,
    prompt: &str,
) -> std::result::Result<String, String> {
    let agent = AgentBuilder::new(
        OpenAIConfig::new(api_key.to_owned())
            .with_base_url(base_url)
            .client()
            .chat(model),
    )
    .build();
    agent
        .prompt(prompt.to_owned())
        .await
        .map(|rsp| rsp.output().to_string())
        .map_err(|err| err.to_string())
}

/// Test an Anthropic upstream with the same URL, auth and timeouts as the
/// gateway.
async fn test_anthropic(
    base_url: &str,
    api_key: &str,
    model: &str,
    idle_timeout: i32,
    timeout: i32,
    prompt: &str,
) -> std::result::Result<String, String> {
    let client = upstream_client(idle_timeout, timeout).map_err(|err| error_chain(&err))?;
    let response = client
        .post(crate::core::gateway::messages_url(base_url))
        .bearer_auth(api_key)
        .header("anthropic-version", TEST_ANTHROPIC_VERSION)
        .json(&serde_json::json!({
            "model": model,
            "max_tokens": TEST_MAX_TOKENS,
            "messages": [{"role": "user", "content": prompt}],
        }))
        .send()
        .await
        .map_err(|err| error_chain(&err))?;
    let status = response.status();
    let body = response.text().await.map_err(|err| error_chain(&err))?;
    if !status.is_success() {
        return Err(format!("status {status}: {body}"));
    }
    let value: serde_json::Value = serde_json::from_str(&body).map_err(|err| error_chain(&err))?;
    Ok(message_text(&value))
}

/// Join the text blocks of a Messages response, ignoring thinking and other
/// block types.
fn message_text(value: &serde_json::Value) -> String {
    value
        .get("content")
        .and_then(|content| content.as_array())
        .map(|blocks| {
            blocks
                .iter()
                .filter(|block| block.get("type").and_then(|kind| kind.as_str()) == Some("text"))
                .filter_map(|block| block.get("text").and_then(|text| text.as_str()))
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::message_text;

    #[test]
    fn joins_text_blocks_after_thinking() {
        let value = serde_json::json!({
            "content": [
                {"type": "thinking", "thinking": "..."},
                {"type": "text", "text": "LLM_TEST_OK"},
            ],
        });
        assert_eq!(message_text(&value), "LLM_TEST_OK");
    }

    #[test]
    fn ignores_non_text_blocks() {
        let value = serde_json::json!({
            "content": [
                {"type": "tool_use", "id": "tool"},
                {"type": "text", "text": "a"},
                {"type": "text", "text": "b"},
            ],
        });
        assert_eq!(message_text(&value), "ab");
        assert_eq!(message_text(&serde_json::json!({})), "");
    }
}
