use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::core::{
    entity::{ModelSchema, ModelSchemas, upstream_llms::Provider},
    gateway::{ANTHROPIC_VERSION, error_chain},
    schema_client, truncate_chars,
    upstream_llm::{UpstreamLlmSchemaReqData, service::UpstreamLlmServiceError},
};

/// Maximum number of model-list pages fetched from an upstream.
const MAX_PAGES: usize = 100;
/// Model-list page size requested from Anthropic-compatible upstreams.
const PAGE_LIMIT: &str = "1000";
/// Maximum error body length included in a schema failure.
const MAX_ERROR_BODY: usize = 4096;

/// Fetch every model exposed by an upstream and convert it into a model schema
/// keyed by model id.
pub async fn fetch_models(
    data: UpstreamLlmSchemaReqData,
) -> Result<ModelSchemas, UpstreamLlmServiceError> {
    let base = data.base.trim();
    if base.is_empty() {
        return Err(UpstreamLlmServiceError::InvalidBase(
            "base is required".to_owned(),
        ));
    }
    let mut url = reqwest::Url::parse(base)
        .map_err(|err| UpstreamLlmServiceError::InvalidBase(err.to_string()))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(UpstreamLlmServiceError::InvalidBase(
            "base must use the http or https scheme".to_owned(),
        ));
    }
    let path = format!("{}/models", url.path().trim_end_matches('/'));
    url.set_path(&path);
    url.set_query(None);
    url.set_fragment(None);

    let client =
        schema_client().map_err(|err| UpstreamLlmServiceError::SchemaFailed(error_chain(&err)))?;
    let anthropic = data.endpoint.provider() == Provider::Anthropic;

    let mut schemas = BTreeMap::new();
    let mut after_id: Option<String> = None;
    for _ in 1..=MAX_PAGES {
        let mut request_url = url.clone();
        if anthropic {
            request_url
                .query_pairs_mut()
                .append_pair("limit", PAGE_LIMIT);
            if let Some(after_id) = &after_id {
                request_url
                    .query_pairs_mut()
                    .append_pair("after_id", after_id);
            }
        }
        let mut request = client.get(request_url);
        if !data.api_key.is_empty() {
            request = request.bearer_auth(&data.api_key);
        }
        if anthropic {
            request = request.header("anthropic-version", ANTHROPIC_VERSION);
        }
        let response = request
            .send()
            .await
            .map_err(|err| UpstreamLlmServiceError::SchemaFailed(error_chain(&err)))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            let body = truncate_chars(&body, MAX_ERROR_BODY);
            return Err(UpstreamLlmServiceError::SchemaFailed(format!(
                "status {status}: {body}"
            )));
        }
        let mut value: Value = response
            .json()
            .await
            .map_err(|err| UpstreamLlmServiceError::SchemaFailed(error_chain(&err)))?;
        let items = value
            .get_mut("data")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| {
                UpstreamLlmServiceError::SchemaFailed(
                    "response does not contain a data array".to_owned(),
                )
            })?;
        for item in std::mem::take(items) {
            let Value::Object(object) = item else {
                return Err(UpstreamLlmServiceError::SchemaFailed(
                    "model entry is not an object".to_owned(),
                ));
            };
            let schema = model_schema(object)?;
            let id = schema.id.clone();
            if schemas.insert(id.clone(), schema).is_some() {
                return Err(UpstreamLlmServiceError::SchemaFailed(format!(
                    "duplicate model id `{id}`"
                )));
            }
        }
        if !anthropic
            || !value
                .get("has_more")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        {
            return Ok(ModelSchemas(schemas));
        }
        let Some(last_id) = value.get("last_id").and_then(Value::as_str) else {
            return Err(UpstreamLlmServiceError::SchemaFailed(
                "has_more is true but last_id is missing".to_owned(),
            ));
        };
        if last_id.is_empty() {
            return Err(UpstreamLlmServiceError::SchemaFailed(
                "has_more is true but last_id is empty".to_owned(),
            ));
        }
        after_id = Some(last_id.to_owned());
    }
    Err(UpstreamLlmServiceError::SchemaFailed(
        "model pagination exceeded the page limit".to_owned(),
    ))
}

/// Convert one upstream model object into a model schema keyed by its id.
fn model_schema(mut object: Map<String, Value>) -> Result<ModelSchema, UpstreamLlmServiceError> {
    let id = object
        .remove("id")
        .and_then(|value| value.as_str().map(str::to_owned))
        .ok_or_else(|| {
            UpstreamLlmServiceError::SchemaFailed("model entry does not contain an id".to_owned())
        })?;
    if id.is_empty() {
        return Err(UpstreamLlmServiceError::SchemaFailed(
            "model entry contains an empty id".to_owned(),
        ));
    }
    Ok(ModelSchema { id, extra: object })
}

#[cfg(test)]
mod tests {
    use actix_cloud::tokio;

    use super::*;
    use crate::core::entity::upstream_llms::Endpoint;

    #[test]
    fn converts_model_entries() {
        let object = serde_json::json!({
            "id": "gpt-4o",
            "object": "model",
            "owned_by": "openai",
        });
        let schema = model_schema(object.as_object().unwrap().clone()).unwrap();

        assert_eq!(schema.id, "gpt-4o");
        assert_eq!(schema.extra["object"], serde_json::json!("model"));
        assert_eq!(schema.extra["owned_by"], serde_json::json!("openai"));
        assert!(!schema.extra.contains_key("id"));
    }

    #[test]
    fn rejects_entries_without_an_id() {
        let object = serde_json::json!({"object": "model"});
        assert!(model_schema(object.as_object().unwrap().clone()).is_err());
    }

    #[actix_cloud::tokio::test]
    async fn rejects_empty_bases() {
        let data = UpstreamLlmSchemaReqData {
            endpoint: Endpoint::OpenAiChatCompletions,
            base: " ".to_owned(),
            api_key: String::new(),
        };
        assert!(matches!(
            fetch_models(data).await,
            Err(UpstreamLlmServiceError::InvalidBase(_))
        ));
    }
}
