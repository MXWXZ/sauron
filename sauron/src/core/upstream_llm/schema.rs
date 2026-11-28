use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::core::{
    entity::{ModelSchema, ModelSchemas},
    gateway::error_chain,
    parse_http_url, schema_client, truncate_chars,
    upstream_llm::{UpstreamLlmSchemaReqData, service::UpstreamLlmServiceError},
};

/// Maximum error body length included in a schema failure.
const MAX_ERROR_BODY: usize = 4096;

/// Fetch every model exposed by an upstream and convert it into a model schema
/// keyed by model id.
pub async fn fetch_models(
    data: UpstreamLlmSchemaReqData,
) -> Result<ModelSchemas, UpstreamLlmServiceError> {
    let url = parse_http_url(&data.url).map_err(UpstreamLlmServiceError::InvalidBase)?;

    let client =
        schema_client().map_err(|err| UpstreamLlmServiceError::SchemaFailed(error_chain(&err)))?;

    let mut request = client.get(url);
    if !data.api_key.is_empty() {
        request = request.bearer_auth(&data.api_key);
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
    let mut schemas = BTreeMap::new();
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
    Ok(ModelSchemas(schemas))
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
    async fn rejects_empty_urls() {
        let data = UpstreamLlmSchemaReqData {
            url: " ".to_owned(),
            api_key: String::new(),
        };
        assert!(matches!(
            fetch_models(data).await,
            Err(UpstreamLlmServiceError::InvalidBase(_))
        ));
    }

    #[actix_cloud::tokio::test]
    async fn rejects_non_http_urls() {
        let data = UpstreamLlmSchemaReqData {
            url: "ftp://example.com/models".to_owned(),
            api_key: String::new(),
        };
        assert!(matches!(
            fetch_models(data).await,
            Err(UpstreamLlmServiceError::InvalidBase(_))
        ));
    }
}
