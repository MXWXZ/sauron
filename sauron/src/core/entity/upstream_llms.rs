use actix_cloud::chrono;
use actix_cloud_extra::{
    HyUuid,
    macros::{entity_behavior, entity_id, entity_timestamp},
};
use sea_orm::entity::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use super::{
    ModelSchemas,
    billing::{Pricing, Quota},
};

/// Upstream LLM provider API flavor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    /// OpenAI-compatible API.
    OpenAI,
    /// Anthropic API.
    Anthropic,
}

/// Gateway API endpoint supported by an upstream LLM.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Endpoint {
    /// OpenAI `POST /chat/completions`.
    #[serde(rename = "openai.chat_completions")]
    OpenAiChatCompletions,
    /// OpenAI `POST /responses`.
    #[serde(rename = "openai.responses")]
    OpenAiResponses,
    /// Anthropic `POST /messages`.
    #[serde(rename = "anthropic.messages")]
    AnthropicMessages,
    /// Anthropic `POST /messages/count_tokens`; native passthrough only,
    /// because the other protocols have no equivalent endpoint.
    #[serde(rename = "anthropic.count_tokens")]
    AnthropicCountTokens,
}

impl Endpoint {
    /// Provider that serves this endpoint.
    pub const fn provider(self) -> Provider {
        match self {
            Self::OpenAiChatCompletions | Self::OpenAiResponses => Provider::OpenAI,
            Self::AnthropicMessages | Self::AnthropicCountTokens => Provider::Anthropic,
        }
    }

    /// Whether the endpoint generates model output, and thus accepts `stream`
    /// and reports generation usage.
    pub const fn is_generation(self) -> bool {
        match self {
            Self::OpenAiChatCompletions | Self::OpenAiResponses | Self::AnthropicMessages => true,
            Self::AnthropicCountTokens => false,
        }
    }

    /// Path appended to the upstream base URL.
    pub const fn path(self) -> &'static str {
        match self {
            Self::OpenAiChatCompletions => "chat/completions",
            Self::OpenAiResponses => "responses",
            Self::AnthropicMessages => "messages",
            Self::AnthropicCountTokens => "messages/count_tokens",
        }
    }

    /// Stable wire id stored in the database and exposed by the API.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OpenAiChatCompletions => "openai.chat_completions",
            Self::OpenAiResponses => "openai.responses",
            Self::AnthropicMessages => "anthropic.messages",
            Self::AnthropicCountTokens => "anthropic.count_tokens",
        }
    }
}

/// Gateway endpoints supported by an upstream, stored as a JSONB array.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, FromJsonQueryResult)]
#[serde(transparent)]
pub struct Endpoints(pub Vec<Endpoint>);

impl Endpoints {
    /// Whether `endpoint` is declared.
    pub fn contains(&self, endpoint: Endpoint) -> bool {
        self.0.contains(&endpoint)
    }

    /// Validate that the list is non-empty and has no duplicates.
    pub fn validate(&self) -> Result<(), String> {
        if self.0.is_empty() {
            return Err("at least one endpoint is required".to_owned());
        }
        for (index, endpoint) in self.0.iter().enumerate() {
            if self.0[..index].contains(endpoint) {
                return Err(format!("duplicate endpoint: {}", endpoint.as_str()));
            }
        }
        Ok(())
    }
}

/// Per-model endpoint overrides, stored as a JSONB object keyed by model id.
///
/// A model absent from the map uses the upstream-level [`Model::endpoints`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, FromJsonQueryResult)]
#[serde(transparent)]
pub struct ModelEndpoints(pub BTreeMap<String, Endpoints>);

#[sea_orm::model]
#[derive(Clone, Debug, PartialEq, Default, DeriveEntityModel, Serialize, Deserialize)]
#[sea_orm(table_name = "upstream_llms")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: HyUuid,
    pub name: String,
    /// Gateway endpoints supported by the upstream by default.
    #[sea_orm(column_type = "JsonBinary")]
    pub endpoints: Endpoints,
    /// Per-model endpoint overrides; a model absent here uses `endpoints`.
    #[serde(default)]
    #[sea_orm(column_type = "JsonBinary")]
    pub model_endpoints: ModelEndpoints,
    /// Base URL of the OpenAI-compatible endpoints (`chat/completions` and
    /// `responses`); empty when the upstream declares no OpenAI endpoint.
    pub openai_base: String,
    /// Base URL of the Anthropic-compatible endpoint (`messages`,
    /// `messages/count_tokens`); empty when the upstream declares no Anthropic
    /// endpoint.
    pub anthropic_base: String,
    pub api_key: String,
    /// Maximum idle time between two response chunks, in seconds.
    pub idle_timeout: i32,
    /// Total timeout of a request to the upstream, in seconds.
    pub timeout: i32,
    /// Maximum number of concurrent gateway attempts; `0` means unlimited.
    /// Enforced by the scheduler, with `N-1` priority-ordered slots plus one
    /// shared slot.
    #[serde(default)]
    pub max_concurrency: i32,
    /// Per-model pricing configuration.
    #[serde(default)]
    #[sea_orm(column_type = "JsonBinary")]
    pub pricing: Pricing,
    /// Daily and monthly spending limits.
    #[serde(default)]
    #[sea_orm(column_type = "JsonBinary")]
    pub quota: Quota,
    /// Consecutive failed upstream requests allowed before cooldown.
    pub max_retry: i32,
    /// Maximum exponential cooldown, in seconds.
    pub max_cooldown: i32,
    pub enable: bool,
    pub last_error: Option<String>,
    /// Model schemas supported by the upstream.
    #[sea_orm(column_type = "JsonBinary")]
    pub model_schema: ModelSchemas,
    pub created_at: DateTimeUtc,
    pub updated_at: DateTimeUtc,
}

impl Model {
    /// Base URL that serves `endpoint`.
    pub fn base_url(&self, endpoint: Endpoint) -> &str {
        match endpoint.provider() {
            Provider::OpenAI => &self.openai_base,
            Provider::Anthropic => &self.anthropic_base,
        }
    }

    /// Endpoints effective for `model`: its own declaration when present,
    /// otherwise the upstream-level default.
    pub fn endpoints_for(&self, model: &str) -> &Endpoints {
        self.model_endpoints.0.get(model).unwrap_or(&self.endpoints)
    }
}

#[entity_id(HyUuid::new())]
#[entity_timestamp]
impl ActiveModel {}

#[entity_behavior]
impl ActiveModelBehavior for ActiveModel {}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    #[test]
    fn endpoint_wire_ids_match_serde() {
        for endpoint in [
            Endpoint::OpenAiChatCompletions,
            Endpoint::OpenAiResponses,
            Endpoint::AnthropicMessages,
            Endpoint::AnthropicCountTokens,
        ] {
            let value = serde_json::to_value(endpoint).unwrap();
            assert_eq!(value, serde_json::json!(endpoint.as_str()));
            assert_eq!(serde_json::from_value::<Endpoint>(value).unwrap(), endpoint);
        }
    }

    #[test]
    fn endpoints_serialize_as_an_array() {
        let endpoints = Endpoints(vec![Endpoint::OpenAiChatCompletions]);
        assert_eq!(
            serde_json::to_value(&endpoints).unwrap(),
            serde_json::json!(["openai.chat_completions"])
        );
        assert_eq!(
            serde_json::from_value::<Endpoints>(serde_json::json!(["anthropic.messages"])).unwrap(),
            Endpoints(vec![Endpoint::AnthropicMessages])
        );
        assert_eq!(
            serde_json::from_value::<Endpoints>(serde_json::json!(["openai.responses"])).unwrap(),
            Endpoints(vec![Endpoint::OpenAiResponses])
        );
        assert_eq!(
            serde_json::from_value::<Endpoints>(serde_json::json!(["anthropic.count_tokens"]))
                .unwrap(),
            Endpoints(vec![Endpoint::AnthropicCountTokens])
        );
    }

    #[test]
    fn unknown_endpoints_are_rejected() {
        assert!(
            serde_json::from_value::<Endpoint>(serde_json::json!("openai.embeddings")).is_err()
        );
    }

    #[test]
    fn contains_matches_declared_endpoints() {
        let endpoints = Endpoints(vec![Endpoint::AnthropicMessages]);
        assert!(endpoints.contains(Endpoint::AnthropicMessages));
        assert!(!endpoints.contains(Endpoint::OpenAiChatCompletions));
    }

    #[test]
    fn model_endpoints_serialize_as_an_object() {
        let model_endpoints = ModelEndpoints(BTreeMap::from([(
            "m".to_owned(),
            Endpoints(vec![Endpoint::AnthropicMessages]),
        )]));
        assert_eq!(
            serde_json::to_value(&model_endpoints).unwrap(),
            serde_json::json!({"m": ["anthropic.messages"]})
        );
        assert_eq!(
            serde_json::from_value::<ModelEndpoints>(
                serde_json::json!({"m": ["openai.responses"]})
            )
            .unwrap(),
            ModelEndpoints(BTreeMap::from([(
                "m".to_owned(),
                Endpoints(vec![Endpoint::OpenAiResponses])
            )]))
        );
        assert_eq!(
            serde_json::from_value::<ModelEndpoints>(serde_json::json!({})).unwrap(),
            ModelEndpoints::default()
        );
    }

    #[test]
    fn endpoints_for_prefers_the_model_override() {
        let model = Model {
            endpoints: Endpoints(vec![Endpoint::OpenAiChatCompletions]),
            model_endpoints: ModelEndpoints(BTreeMap::from([(
                "override".to_owned(),
                Endpoints(vec![Endpoint::AnthropicMessages]),
            )])),
            ..Default::default()
        };
        assert_eq!(
            model.endpoints_for("override"),
            &Endpoints(vec![Endpoint::AnthropicMessages])
        );
        assert_eq!(
            model.endpoints_for("missing"),
            &Endpoints(vec![Endpoint::OpenAiChatCompletions])
        );
    }

    #[test]
    fn validates_endpoints() {
        assert!(Endpoints::default().validate().is_err());
        assert!(
            Endpoints(vec![Endpoint::OpenAiChatCompletions])
                .validate()
                .is_ok()
        );
        assert!(
            Endpoints(vec![
                Endpoint::OpenAiChatCompletions,
                Endpoint::AnthropicMessages,
            ])
            .validate()
            .is_ok()
        );
        assert!(
            Endpoints(vec![
                Endpoint::AnthropicMessages,
                Endpoint::AnthropicMessages,
            ])
            .validate()
            .is_err()
        );
    }

    #[test]
    fn selects_the_base_url_by_endpoint_provider() {
        let model = Model {
            openai_base: "https://openai.example".to_owned(),
            anthropic_base: "https://anthropic.example".to_owned(),
            ..Default::default()
        };
        assert_eq!(
            model.base_url(Endpoint::OpenAiChatCompletions),
            "https://openai.example"
        );
        assert_eq!(
            model.base_url(Endpoint::OpenAiResponses),
            "https://openai.example"
        );
        assert_eq!(
            model.base_url(Endpoint::AnthropicMessages),
            "https://anthropic.example"
        );
        assert_eq!(
            model.base_url(Endpoint::AnthropicCountTokens),
            "https://anthropic.example"
        );
    }

    #[test]
    fn count_tokens_is_anthropic_and_not_generation() {
        let endpoint = Endpoint::AnthropicCountTokens;
        assert_eq!(endpoint.provider(), Provider::Anthropic);
        assert_eq!(endpoint.path(), "messages/count_tokens");
        assert!(!endpoint.is_generation());
        assert!(Endpoint::AnthropicMessages.is_generation());
    }
}
