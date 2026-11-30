use std::collections::{HashMap, HashSet};

use actix_cloud_extra::{
    HyUuid,
    api::{Condition, PaginationParam},
};
use anyhow::Result;
use futures_util::future::join_all;
use sea_orm::{
    ConnectionTrait, DbErr, Order, SqlErr, TransactionSession, TransactionTrait,
    prelude::*,
    sea_query::{Expr, ExprTrait},
};

use crate::core::{
    entity::{
        ModelSchemas,
        upstream_llms::{self, Endpoint, ModelEndpoints, Provider},
    },
    gateway::{ANTHROPIC_VERSION, endpoint_url, error_chain, upstream_client},
    ilike_id, ilike_query, ilike_term, json_key_term_expr,
    upstream_llm::{
        TEST_EXPECTED, TEST_MAX_TOKENS, UpstreamLlmBatchItem, UpstreamLlmConfig,
        UpstreamLlmCreateReqData, UpstreamLlmListQuery, UpstreamLlmTestResult,
        UpstreamLlmUpdateReqData, repo::UpstreamLlmRepo,
    },
};

#[derive(Debug, thiserror::Error)]
pub enum UpstreamLlmServiceError {
    #[error("upstream LLM not found")]
    NotFound,
    #[error("upstream LLM name already exists")]
    NameExists,
    #[error("invalid upstream LLM endpoints: {0}")]
    InvalidEndpoints(String),
    #[error("invalid upstream LLM base URL: {0}")]
    InvalidBase(String),
    #[error("invalid upstream LLM batch: {0}")]
    InvalidBatch(String),
    #[error("model is not declared by upstream LLM: {0}")]
    ModelNotDeclared(String),
    #[error("failed to fetch upstream LLM models: {0}")]
    SchemaFailed(String),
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

    /// List upstream LLMs, newest first by default; `q` matches names, ids and
    /// model ids, `endpoint`/`enable` filter, and `sort` accepts `created_at`.
    pub async fn list(
        &self,
        filter: UpstreamLlmListQuery,
        page: PaginationParam,
    ) -> Result<(Vec<upstream_llms::Model>, u64), UpstreamLlmServiceError> {
        let UpstreamLlmListQuery {
            q,
            endpoint,
            enable,
            sort,
        } = filter;
        let endpoint = endpoint.filter(|endpoints| !endpoints.is_empty());
        let cond = Condition::new_all()
            .add_option(q.as_ref().and_then(|q| {
                ilike_query(q, |term| {
                    ilike_term(&upstream_llms::Column::Name, term)
                        .or(json_key_term_expr(
                            &upstream_llms::Column::ModelSchema,
                            term,
                        ))
                        .or(ilike_id(&upstream_llms::Column::Id, term))
                })
            }))
            .add_option(endpoint.as_deref().map(endpoint_condition))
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

    pub async fn get(&self, id: HyUuid) -> Result<upstream_llms::Model, UpstreamLlmServiceError> {
        UpstreamLlmRepo::find_by_id(self.db, &id)
            .await
            .map_err(anyhow::Error::from)?
            .ok_or(UpstreamLlmServiceError::NotFound)
    }

    pub async fn find_by_name(
        &self,
        name: &str,
    ) -> Result<Option<upstream_llms::Model>, UpstreamLlmServiceError> {
        Ok(UpstreamLlmRepo::find_by_name(self.db, name).await?)
    }

    pub async fn create(
        &self,
        data: UpstreamLlmCreateReqData,
    ) -> Result<upstream_llms::Model, UpstreamLlmServiceError> {
        data.config
            .endpoints
            .validate()
            .map_err(UpstreamLlmServiceError::InvalidEndpoints)?;
        validate_model_endpoints(&data.config.model_schema, &data.config.model_endpoints)?;
        validate_bases(
            &data.config.endpoints,
            &data.config.model_endpoints,
            &data.config.openai_base,
            &data.config.anthropic_base,
        )?;
        match UpstreamLlmRepo::create(self.db, data).await {
            Ok(upstream) => Ok(upstream),
            // `name` is the only unique column.
            Err(e) if matches!(e.sql_err(), Some(SqlErr::UniqueConstraintViolation(_))) => {
                Err(UpstreamLlmServiceError::NameExists)
            }
            Err(e) => Err(UpstreamLlmServiceError::Other(e.into())),
        }
    }

    /// Create one upstream per item from `template` in one transaction.
    pub async fn create_many(
        &self,
        template: UpstreamLlmConfig,
        items: Vec<UpstreamLlmBatchItem>,
    ) -> Result<Vec<upstream_llms::Model>, UpstreamLlmServiceError>
    where
        C: TransactionTrait,
    {
        let tx = self.db.begin().await.map_err(anyhow::Error::from)?;
        let created = {
            let service = UpstreamLlmService::new(&tx);
            service.create_many_inner(template, items).await
        }?;
        tx.commit().await.map_err(anyhow::Error::from)?;
        Ok(created)
    }

    async fn create_many_inner(
        &self,
        template: UpstreamLlmConfig,
        items: Vec<UpstreamLlmBatchItem>,
    ) -> Result<Vec<upstream_llms::Model>, UpstreamLlmServiceError> {
        validate_batch_names(&items)?;
        let names: Vec<String> = items.iter().map(|item| item.name.clone()).collect();
        let mut existing = UpstreamLlmRepo::find_existing_names(self.db, &names).await?;
        if !existing.is_empty() {
            existing.sort();
            return Err(UpstreamLlmServiceError::InvalidBatch(format!(
                "upstream LLM names already exist: {}",
                existing.join(", ")
            )));
        }
        let mut created = Vec::with_capacity(items.len());
        for item in items {
            let name = item.name.clone();
            let upstream = self
                .create(template.clone().into_create_data(item))
                .await
                .map_err(|err| {
                    UpstreamLlmServiceError::InvalidBatch(format!(
                        "failed to create `{name}`: {err}"
                    ))
                })?;
            created.push(upstream);
        }
        Ok(created)
    }

    /// Update the provided fields of upstream LLM `id`; a base URL is required
    /// for every declared provider family.
    pub async fn update(
        &self,
        id: HyUuid,
        mut data: UpstreamLlmUpdateReqData,
    ) -> Result<upstream_llms::Model, UpstreamLlmServiceError> {
        if data.is_noop() {
            return self.get(id).await;
        }
        if let Some(endpoints) = &data.config.endpoints {
            endpoints
                .validate()
                .map_err(UpstreamLlmServiceError::InvalidEndpoints)?;
        }
        if data.config.touches_endpoint_config() {
            let current = self.get(id).await?;
            let endpoints = data.config.endpoints.as_ref().unwrap_or(&current.endpoints);
            let model_schema = data
                .config
                .model_schema
                .as_ref()
                .unwrap_or(&current.model_schema);
            // Removing a model from the schema also drops its override; the
            // client does not have to send both fields together.
            let persisted = match data.config.model_endpoints.take() {
                Some(model_endpoints) => Some(model_endpoints),
                None if data.config.model_schema.is_some() => {
                    let pruned = prune_model_endpoints(model_schema, &current.model_endpoints);
                    (pruned != current.model_endpoints).then_some(pruned)
                }
                None => None,
            };
            let model_endpoints = persisted.as_ref().unwrap_or(&current.model_endpoints);
            validate_model_endpoints(model_schema, model_endpoints)?;
            let openai_base = data
                .config
                .openai_base
                .as_deref()
                .unwrap_or(&current.openai_base);
            let anthropic_base = data
                .config
                .anthropic_base
                .as_deref()
                .unwrap_or(&current.anthropic_base);
            validate_bases(endpoints, model_endpoints, openai_base, anthropic_base)?;
            data.config.model_endpoints = persisted;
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

    /// Apply `patch` to every id in one transaction.
    pub async fn update_many(
        &self,
        ids: &[HyUuid],
        patch: UpstreamLlmUpdateReqData,
    ) -> Result<Vec<upstream_llms::Model>, UpstreamLlmServiceError>
    where
        C: TransactionTrait,
    {
        let tx = self.db.begin().await.map_err(anyhow::Error::from)?;
        let updated = {
            let service = UpstreamLlmService::new(&tx);
            service.update_many_inner(ids, patch).await
        }?;
        tx.commit().await.map_err(anyhow::Error::from)?;
        Ok(updated)
    }

    async fn update_many_inner(
        &self,
        ids: &[HyUuid],
        patch: UpstreamLlmUpdateReqData,
    ) -> Result<Vec<upstream_llms::Model>, UpstreamLlmServiceError> {
        validate_batch_patch(ids, &patch)?;
        let existing = UpstreamLlmRepo::find_names(self.db, ids).await?;
        if existing.len() != ids.len() {
            let found: HashSet<HyUuid> = existing.iter().map(|(id, _)| *id).collect();
            let missing: Vec<String> = ids
                .iter()
                .filter(|id| !found.contains(id))
                .map(|id| id.to_string())
                .collect();
            return Err(UpstreamLlmServiceError::InvalidBatch(format!(
                "upstream LLMs not found: {}",
                missing.join(", ")
            )));
        }
        let names: HashMap<HyUuid, String> = existing.into_iter().collect();
        let mut updated = Vec::with_capacity(ids.len());
        for id in ids {
            match self.update(*id, patch.clone()).await {
                Ok(upstream) => updated.push(upstream),
                Err(err) => {
                    let name = names.get(id).map(String::as_str).unwrap_or_default();
                    return Err(UpstreamLlmServiceError::InvalidBatch(format!(
                        "failed to update `{name}`: {err}"
                    )));
                }
            }
        }
        Ok(updated)
    }

    /// Test every endpoint effective for `model` and store a failure summary in
    /// `last_error` (`None` when all pass). The model must be declared by the
    /// upstream's model schema.
    pub async fn test(
        &self,
        id: HyUuid,
        model: String,
    ) -> Result<(upstream_llms::Model, Vec<UpstreamLlmTestResult>), UpstreamLlmServiceError> {
        let upstream = self.get(id).await?;
        validate_test_model(&upstream, &model)?;
        upstream
            .endpoints_for(&model)
            .validate()
            .map_err(UpstreamLlmServiceError::InvalidEndpoints)?;
        let (last_error, results) = test_upstream(&upstream, &model).await;
        let upstream = UpstreamLlmRepo::update_last_error(self.db, id, last_error)
            .await
            .map_err(UpstreamLlmServiceError::from_update_err)?;
        Ok((upstream, results))
    }

    /// Store `last_error` without touching the route cache.
    pub async fn set_last_error(
        &self,
        id: HyUuid,
        last_error: Option<String>,
    ) -> Result<upstream_llms::Model, UpstreamLlmServiceError> {
        UpstreamLlmRepo::update_last_error(self.db, id, last_error)
            .await
            .map_err(UpstreamLlmServiceError::from_update_err)
    }

    pub async fn delete(
        &self,
        id: HyUuid,
    ) -> Result<upstream_llms::Model, UpstreamLlmServiceError> {
        let model = UpstreamLlmRepo::delete(self.db, id)
            .await
            .map_err(anyhow::Error::from)?;
        model.ok_or(UpstreamLlmServiceError::NotFound)
    }

    pub async fn delete_many(
        &self,
        ids: &[HyUuid],
    ) -> Result<Vec<upstream_llms::Model>, UpstreamLlmServiceError> {
        Ok(UpstreamLlmRepo::delete_many(self.db, ids)
            .await
            .map_err(anyhow::Error::from)?)
    }
}

/// Validate that `model` is declared by the upstream's model schema.
fn validate_test_model(
    upstream: &upstream_llms::Model,
    model: &str,
) -> Result<(), UpstreamLlmServiceError> {
    if upstream.model_schema.0.contains_key(model) {
        Ok(())
    } else {
        Err(UpstreamLlmServiceError::ModelNotDeclared(model.to_owned()))
    }
}

/// Validate the identity rows of a batch create request.
fn validate_batch_names(items: &[UpstreamLlmBatchItem]) -> Result<(), UpstreamLlmServiceError> {
    if items.is_empty() {
        return Err(UpstreamLlmServiceError::InvalidBatch(
            "at least one item is required".to_owned(),
        ));
    }
    let mut seen = HashSet::with_capacity(items.len());
    for item in items {
        if !seen.insert(item.name.as_str()) {
            return Err(UpstreamLlmServiceError::InvalidBatch(format!(
                "duplicate upstream LLM name: {}",
                item.name
            )));
        }
    }
    Ok(())
}

/// Validate the ids and patch of a batch update request.
fn validate_batch_patch(
    ids: &[HyUuid],
    patch: &UpstreamLlmUpdateReqData,
) -> Result<(), UpstreamLlmServiceError> {
    if ids.is_empty() {
        return Err(UpstreamLlmServiceError::InvalidBatch(
            "at least one upstream LLM id is required".to_owned(),
        ));
    }
    let mut seen = HashSet::with_capacity(ids.len());
    for id in ids {
        if !seen.insert(*id) {
            return Err(UpstreamLlmServiceError::InvalidBatch(format!(
                "duplicate upstream LLM id: {id}"
            )));
        }
    }
    if patch.name.is_some() || patch.api_key.is_some() {
        return Err(UpstreamLlmServiceError::InvalidBatch(
            "batch update cannot change name or api_key".to_owned(),
        ));
    }
    if patch.is_noop() {
        return Err(UpstreamLlmServiceError::InvalidBatch(
            "batch update patch is empty".to_owned(),
        ));
    }
    Ok(())
}

/// Validate per-model endpoint overrides: each model must be declared by the
/// schema and each endpoint list must be non-empty and duplicate-free.
fn validate_model_endpoints(
    model_schema: &ModelSchemas,
    model_endpoints: &ModelEndpoints,
) -> Result<(), UpstreamLlmServiceError> {
    for (model, endpoints) in &model_endpoints.0 {
        if !model_schema.0.contains_key(model) {
            return Err(UpstreamLlmServiceError::InvalidEndpoints(format!(
                "model `{model}` is not declared by model_schema"
            )));
        }
        endpoints.validate().map_err(|reason| {
            UpstreamLlmServiceError::InvalidEndpoints(format!("model `{model}`: {reason}"))
        })?;
    }
    Ok(())
}

/// Drop endpoint overrides whose model is no longer declared by the schema.
fn prune_model_endpoints(
    model_schema: &ModelSchemas,
    model_endpoints: &ModelEndpoints,
) -> ModelEndpoints {
    ModelEndpoints(
        model_endpoints
            .0
            .iter()
            .filter(|(model, _)| model_schema.0.contains_key(*model))
            .map(|(model, endpoints)| (model.clone(), endpoints.clone()))
            .collect(),
    )
}

/// Validate that each provider family used by the upstream default endpoints or
/// any per-model override has a base URL.
fn validate_bases(
    endpoints: &upstream_llms::Endpoints,
    model_endpoints: &ModelEndpoints,
    openai_base: &str,
    anthropic_base: &str,
) -> Result<(), UpstreamLlmServiceError> {
    let needs = |provider: Provider| {
        endpoints
            .0
            .iter()
            .chain(
                model_endpoints
                    .0
                    .values()
                    .flat_map(|endpoints| endpoints.0.iter()),
            )
            .any(|endpoint| endpoint.provider() == provider)
    };
    if needs(Provider::OpenAI) && openai_base.trim().is_empty() {
        return Err(UpstreamLlmServiceError::InvalidBase(
            "openai_base is required when an OpenAI endpoint is declared".to_owned(),
        ));
    }
    if needs(Provider::Anthropic) && anthropic_base.trim().is_empty() {
        return Err(UpstreamLlmServiceError::InvalidBase(
            "anthropic_base is required when an Anthropic endpoint is declared".to_owned(),
        ));
    }
    Ok(())
}

/// SQL condition matching upstreams that declare any of `endpoints`, either as
/// the upstream default or as a per-model override.
fn endpoint_condition(endpoints: &[Endpoint]) -> sea_orm::Condition {
    endpoints
        .iter()
        .fold(Condition::any(), |condition, endpoint| {
            condition.add(Expr::cust_with_values(
                "jsonb_exists(endpoints, $1) OR EXISTS (SELECT 1 FROM \
                 jsonb_each(model_endpoints) AS me(model, endpoints) \
                 WHERE jsonb_exists(me.endpoints, $1))",
                [endpoint.as_str()],
            ))
        })
}

/// Send the test prompt to every declared endpoint; one failure does not stop
/// the remaining endpoints. Returns the `last_error` summary and the results.
async fn test_upstream(
    upstream: &upstream_llms::Model,
    model: &str,
) -> (Option<String>, Vec<UpstreamLlmTestResult>) {
    let prompt = format!("Please answer {TEST_EXPECTED} directly.");
    let endpoints = upstream.endpoints_for(model);
    let outcomes = join_all(
        endpoints
            .0
            .iter()
            .map(|endpoint| test_endpoint(upstream, *endpoint, model, &prompt)),
    )
    .await;
    let results: Vec<UpstreamLlmTestResult> = endpoints
        .0
        .iter()
        .copied()
        .zip(outcomes)
        .map(|(endpoint, error)| UpstreamLlmTestResult { endpoint, error })
        .collect();
    let last_error = summarize_failures(&results);
    (last_error, results)
}

/// Probe one declared endpoint with the test prompt.
async fn test_endpoint(
    upstream: &upstream_llms::Model,
    endpoint: Endpoint,
    model: &str,
    prompt: &str,
) -> Option<String> {
    match endpoint {
        Endpoint::OpenAiChatCompletions => {
            expect_test_text(test_openai(upstream, model, prompt).await).err()
        }
        Endpoint::OpenAiResponses => {
            expect_test_text(test_openai_responses(upstream, model, prompt).await).err()
        }
        Endpoint::AnthropicMessages => {
            expect_test_text(test_anthropic(upstream, model, prompt).await).err()
        }
        Endpoint::AnthropicCountTokens => test_anthropic_count_tokens(upstream, model, prompt)
            .await
            .err(),
    }
}

/// Check that a generation probe answered with the expected text.
fn expect_test_text(
    outcome: std::result::Result<String, String>,
) -> std::result::Result<(), String> {
    let output = outcome?;
    let output = output.trim();
    if output == TEST_EXPECTED {
        Ok(())
    } else {
        Err(format!("Expect {TEST_EXPECTED}, got {output}"))
    }
}

/// Body of a Messages-shaped probe request; `max_tokens` is omitted for token
/// counting, which takes no generation parameters.
fn messages_test_body(model: &str, prompt: &str, max_tokens: Option<u64>) -> serde_json::Value {
    let mut body = serde_json::json!({
        "model": model,
        "messages": [{"role": "user", "content": prompt}],
    });
    if let Some(max_tokens) = max_tokens {
        body["max_tokens"] = max_tokens.into();
    }
    body
}

/// Summarize failed endpoints for the upstream `last_error` field.
fn summarize_failures(results: &[UpstreamLlmTestResult]) -> Option<String> {
    let failures: Vec<String> = results
        .iter()
        .filter_map(|result| {
            result
                .error
                .as_ref()
                .map(|error| format!("{}: {error}", result.endpoint.as_str()))
        })
        .collect();
    (!failures.is_empty()).then(|| failures.join("; "))
}

/// Test an Anthropic token-counting upstream. The probe expects a positive
/// `input_tokens` count instead of generated text. Some Anthropic-compatible
/// providers require `max_tokens` even on `count_tokens`, so a rejection of the
/// standard body is retried with a placeholder value.
async fn test_anthropic_count_tokens(
    upstream: &upstream_llms::Model,
    model: &str,
    prompt: &str,
) -> std::result::Result<(), String> {
    let value = match send_test_request(
        upstream,
        Endpoint::AnthropicCountTokens,
        &messages_test_body(model, prompt, None),
    )
    .await
    {
        Ok(value) => value,
        Err(err) if rejects_missing_max_tokens(&err) => {
            send_test_request(
                upstream,
                Endpoint::AnthropicCountTokens,
                &messages_test_body(model, prompt, Some(1)),
            )
            .await?
        }
        Err(err) => return Err(err),
    };
    match value
        .get("input_tokens")
        .and_then(serde_json::Value::as_u64)
    {
        Some(tokens) if tokens > 0 => Ok(()),
        _ => Err(format!("missing or invalid input_tokens: {value}")),
    }
}

/// Whether `error` is a provider-specific rejection of a `count_tokens`
/// request without `max_tokens`.
fn rejects_missing_max_tokens(error: &str) -> bool {
    error.contains("max_tokens must be greater than or equal to 0")
}

/// Test an OpenAI Chat Completions upstream.
async fn test_openai(
    upstream: &upstream_llms::Model,
    model: &str,
    prompt: &str,
) -> std::result::Result<String, String> {
    let value = send_test_request(
        upstream,
        Endpoint::OpenAiChatCompletions,
        &messages_test_body(model, prompt, Some(TEST_MAX_TOKENS)),
    )
    .await?;
    Ok(chat_text(&value))
}

/// Text of the first OpenAI Chat Completions choice.
fn chat_text(value: &serde_json::Value) -> String {
    value
        .get("choices")
        .and_then(|choices| choices.as_array())
        .and_then(|choices| choices.first())
        .and_then(|choice| choice.get("message"))
        .and_then(|message| message.get("content"))
        .and_then(|content| content.as_str())
        .unwrap_or_default()
        .to_owned()
}

/// URL of the self-test request for `endpoint`.
fn test_url(upstream: &upstream_llms::Model, endpoint: Endpoint) -> String {
    endpoint_url(upstream.base_url(endpoint), endpoint)
}

/// Send `body` to `endpoint` of `upstream` and parse the JSON response.
async fn send_test_request(
    upstream: &upstream_llms::Model,
    endpoint: Endpoint,
    body: &serde_json::Value,
) -> std::result::Result<serde_json::Value, String> {
    let client = upstream_client(upstream.idle_timeout, upstream.timeout)
        .map_err(|err| error_chain(&err))?;
    let mut request = client
        .post(test_url(upstream, endpoint))
        .bearer_auth(&upstream.api_key)
        .json(body);
    if endpoint.provider() == Provider::Anthropic {
        request = request.header("anthropic-version", ANTHROPIC_VERSION);
    }
    let response = request.send().await.map_err(|err| error_chain(&err))?;
    let status = response.status();
    let body = response.text().await.map_err(|err| error_chain(&err))?;
    if !status.is_success() {
        return Err(format!("status {status}: {body}"));
    }
    serde_json::from_str(&body).map_err(|err| error_chain(&err))
}

/// Test an OpenAI Responses upstream.
async fn test_openai_responses(
    upstream: &upstream_llms::Model,
    model: &str,
    prompt: &str,
) -> std::result::Result<String, String> {
    let value = send_test_request(
        upstream,
        Endpoint::OpenAiResponses,
        &serde_json::json!({
            "model": model,
            "input": prompt,
            "max_output_tokens": TEST_MAX_TOKENS,
        }),
    )
    .await?;
    Ok(responses_text(&value))
}

/// Join the `output_text` content blocks of a Responses body.
fn responses_text(value: &serde_json::Value) -> String {
    if let Some(text) = value.get("output_text").and_then(|text| text.as_str()) {
        return text.to_owned();
    }
    value
        .get("output")
        .and_then(|output| output.as_array())
        .map(|items| {
            items
                .iter()
                .filter(|item| item.get("type").and_then(|kind| kind.as_str()) == Some("message"))
                .filter_map(|item| item.get("content").and_then(|content| content.as_array()))
                .flatten()
                .filter(|block| {
                    block.get("type").and_then(|kind| kind.as_str()) == Some("output_text")
                })
                .filter_map(|block| block.get("text").and_then(|text| text.as_str()))
                .collect()
        })
        .unwrap_or_default()
}

/// Test an Anthropic upstream.
async fn test_anthropic(
    upstream: &upstream_llms::Model,
    model: &str,
    prompt: &str,
) -> std::result::Result<String, String> {
    let value = send_test_request(
        upstream,
        Endpoint::AnthropicMessages,
        &messages_test_body(model, prompt, Some(TEST_MAX_TOKENS)),
    )
    .await?;
    Ok(message_text(&value))
}

/// Join the text blocks of a Messages response, ignoring other block types.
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
    use std::collections::BTreeMap;

    use actix_cloud_extra::HyUuid;
    use sea_orm::sea_query::{Alias, PostgresQueryBuilder, Query};

    use super::{
        UpstreamLlmServiceError, UpstreamLlmTestResult, chat_text, endpoint_condition,
        message_text, prune_model_endpoints, rejects_missing_max_tokens, responses_text,
        summarize_failures, test_url, validate_bases, validate_batch_names, validate_batch_patch,
        validate_model_endpoints, validate_test_model,
    };
    use crate::core::{
        entity::{
            ModelSchemas,
            upstream_llms::{self, Endpoint, Endpoints, ModelEndpoints},
        },
        upstream_llm::{UpstreamLlmBatchItem, UpstreamLlmUpdateReqData},
    };

    #[test]
    fn test_model_must_be_declared() {
        let upstream = upstream_llms::Model {
            model_schema: serde_json::from_value(serde_json::json!({"m": {"id": "m"}})).unwrap(),
            ..Default::default()
        };
        assert!(validate_test_model(&upstream, "m").is_ok());
        assert!(matches!(
            validate_test_model(&upstream, "missing"),
            Err(UpstreamLlmServiceError::ModelNotDeclared(model)) if model == "missing"
        ));
    }

    #[test]
    fn endpoint_condition_uses_postgres_placeholders() {
        let condition =
            endpoint_condition(&[Endpoint::OpenAiChatCompletions, Endpoint::AnthropicMessages]);
        let (sql, values) = Query::select()
            .column(Alias::new("name"))
            .from(Alias::new("t"))
            .cond_where(condition)
            .build(PostgresQueryBuilder);
        assert!(sql.contains("jsonb_exists(endpoints, $1)"), "{sql}");
        assert!(sql.contains("jsonb_each(model_endpoints)"), "{sql}");
        assert!(sql.contains("jsonb_exists(me.endpoints, $2)"), "{sql}");
        assert!(sql.contains("jsonb_exists(endpoints, $3)"), "{sql}");
        assert!(sql.contains("jsonb_exists(me.endpoints, $4)"), "{sql}");
        assert!(!sql.contains('?'), "{sql}");
        assert_eq!(values.0.len(), 4);
    }

    #[test]
    fn summarize_failures_lists_only_failed_endpoints() {
        let results = vec![
            UpstreamLlmTestResult {
                endpoint: Endpoint::OpenAiChatCompletions,
                error: None,
            },
            UpstreamLlmTestResult {
                endpoint: Endpoint::AnthropicMessages,
                error: Some("boom".to_owned()),
            },
        ];
        assert_eq!(
            summarize_failures(&results).as_deref(),
            Some("anthropic.messages: boom")
        );
        assert_eq!(summarize_failures(&results[..1]), None);

        let results = vec![
            UpstreamLlmTestResult {
                endpoint: Endpoint::OpenAiChatCompletions,
                error: Some("a".to_owned()),
            },
            UpstreamLlmTestResult {
                endpoint: Endpoint::AnthropicMessages,
                error: Some("b".to_owned()),
            },
        ];
        assert_eq!(
            summarize_failures(&results).as_deref(),
            Some("openai.chat_completions: a; anthropic.messages: b")
        );
    }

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

    #[test]
    fn self_test_uses_the_base_and_path_of_each_endpoint() {
        let upstream = upstream_llms::Model {
            openai_base: "https://openai.example/v1".to_owned(),
            anthropic_base: "https://anthropic.example".to_owned(),
            ..Default::default()
        };
        assert_eq!(
            test_url(&upstream, Endpoint::OpenAiChatCompletions),
            "https://openai.example/v1/chat/completions"
        );
        assert_eq!(
            test_url(&upstream, Endpoint::OpenAiResponses),
            "https://openai.example/v1/responses"
        );
        assert_eq!(
            test_url(&upstream, Endpoint::AnthropicMessages),
            "https://anthropic.example/messages"
        );
    }

    #[test]
    fn extracts_chat_completion_text() {
        let value = serde_json::json!({
            "choices": [{"message": {"role": "assistant", "content": "LLM_TEST_OK"}}],
        });
        assert_eq!(chat_text(&value), "LLM_TEST_OK");
        assert_eq!(chat_text(&serde_json::json!({})), "");
    }

    #[test]
    fn joins_responses_output_text_blocks() {
        let value = serde_json::json!({
            "output": [
                {"type": "reasoning", "content": [{"type": "output_text", "text": "skip"}]},
                {
                    "type": "message",
                    "content": [
                        {"type": "output_text", "text": "LLM_"},
                        {"type": "output_text", "text": "TEST_OK"},
                    ],
                },
            ],
        });
        assert_eq!(responses_text(&value), "LLM_TEST_OK");
        assert_eq!(
            responses_text(&serde_json::json!({"output_text": "direct"})),
            "direct"
        );
        assert_eq!(responses_text(&serde_json::json!({})), "");
    }

    #[test]
    fn validates_bases_against_declared_endpoints() {
        let empty = ModelEndpoints::default();
        let openai = Endpoints(vec![
            Endpoint::OpenAiChatCompletions,
            Endpoint::OpenAiResponses,
        ]);
        assert!(validate_bases(&openai, &empty, "https://openai", "").is_ok());
        assert!(validate_bases(&openai, &empty, "", "https://anthropic").is_err());
        assert!(validate_bases(&openai, &empty, " ", "https://anthropic").is_err());

        let anthropic = Endpoints(vec![Endpoint::AnthropicMessages]);
        assert!(validate_bases(&anthropic, &empty, "", "https://anthropic").is_ok());
        assert!(validate_bases(&anthropic, &empty, "https://openai", "").is_err());

        let mixed = Endpoints(vec![Endpoint::OpenAiResponses, Endpoint::AnthropicMessages]);
        assert!(validate_bases(&mixed, &empty, "https://openai", "https://anthropic").is_ok());
        assert!(validate_bases(&mixed, &empty, "https://openai", " ").is_err());

        // A model override may introduce a provider family absent from the
        // upstream default endpoints.
        let overrides = ModelEndpoints(BTreeMap::from([(
            "m".to_owned(),
            Endpoints(vec![Endpoint::AnthropicMessages]),
        )]));
        assert!(validate_bases(&openai, &overrides, "https://openai", "").is_err());
        assert!(validate_bases(&openai, &overrides, "https://openai", "https://anthropic").is_ok());
    }

    #[test]
    fn validates_model_endpoint_overrides() {
        let schema: ModelSchemas =
            serde_json::from_value(serde_json::json!({"m": {"id": "m"}})).unwrap();
        let endpoints = Endpoints(vec![Endpoint::OpenAiChatCompletions]);

        assert!(validate_model_endpoints(&schema, &ModelEndpoints::default()).is_ok());
        assert!(
            validate_model_endpoints(
                &schema,
                &ModelEndpoints(BTreeMap::from([("m".to_owned(), endpoints.clone())]))
            )
            .is_ok()
        );

        // Undeclared model.
        assert!(
            validate_model_endpoints(
                &schema,
                &ModelEndpoints(BTreeMap::from([("other".to_owned(), endpoints.clone())]))
            )
            .is_err()
        );
        // Empty endpoint list.
        assert!(
            validate_model_endpoints(
                &schema,
                &ModelEndpoints(BTreeMap::from([("m".to_owned(), Endpoints::default())]))
            )
            .is_err()
        );
        // Duplicate endpoint.
        assert!(
            validate_model_endpoints(
                &schema,
                &ModelEndpoints(BTreeMap::from([(
                    "m".to_owned(),
                    Endpoints(vec![
                        Endpoint::OpenAiChatCompletions,
                        Endpoint::OpenAiChatCompletions,
                    ])
                )]))
            )
            .is_err()
        );
    }

    #[test]
    fn prunes_overrides_of_undeclared_models() {
        let schema: ModelSchemas =
            serde_json::from_value(serde_json::json!({"m": {"id": "m"}})).unwrap();
        let endpoints = Endpoints(vec![Endpoint::OpenAiChatCompletions]);
        let model_endpoints = ModelEndpoints(BTreeMap::from([
            ("m".to_owned(), endpoints.clone()),
            ("gone".to_owned(), endpoints.clone()),
        ]));

        let pruned = prune_model_endpoints(&schema, &model_endpoints);
        assert_eq!(
            pruned,
            ModelEndpoints(BTreeMap::from([("m".to_owned(), endpoints)]))
        );
    }

    #[test]
    fn detects_count_tokens_max_tokens_rejection() {
        assert!(rejects_missing_max_tokens(
            "status 400 Bad Request: {\"error\":\"max_tokens must be greater than or equal to 0\"}"
        ));
        assert!(!rejects_missing_max_tokens("status 500: boom"));
    }

    #[test]
    fn validates_batch_names() {
        let item = |name: &str| UpstreamLlmBatchItem {
            name: name.to_owned(),
            api_key: String::new(),
        };
        assert!(validate_batch_names(&[]).is_err());
        assert!(validate_batch_names(&[item("a"), item("b")]).is_ok());
        assert!(validate_batch_names(&[item("a"), item("a")]).is_err());
    }

    #[test]
    fn validates_batch_update_requests() {
        let id = HyUuid::new();
        let patch: UpstreamLlmUpdateReqData =
            serde_json::from_value(serde_json::json!({"timeout": 2})).unwrap();
        assert!(validate_batch_patch(&[id], &patch).is_ok());

        assert!(validate_batch_patch(&[], &patch).is_err());
        assert!(validate_batch_patch(&[id, id], &patch).is_err());

        let identity: UpstreamLlmUpdateReqData =
            serde_json::from_value(serde_json::json!({"api_key": "key"})).unwrap();
        assert!(validate_batch_patch(&[id], &identity).is_err());

        let empty: UpstreamLlmUpdateReqData =
            serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(validate_batch_patch(&[id], &empty).is_err());
    }
}
