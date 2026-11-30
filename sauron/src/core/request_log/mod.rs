pub mod api;
pub(crate) mod body;
mod repo;
pub mod service;
#[cfg(test)]
pub(crate) mod test_support;

use std::time::Duration;

use actix_cloud::chrono::{DateTime, Utc};
use actix_cloud_extra::HyUuid;
use sea_orm::prelude::Decimal;
use serde::{Deserialize, Serialize};
use validator::Validate;

use crate::core::entity::{
    request_logs::{self, ConversionLosses, RequestParams, Status},
    upstream_llms::Endpoint,
};

/// Fallback cache TTL used before the routed upstream timeout is known.
pub(crate) const DEFAULT_CACHE_TTL: Duration = Duration::from_secs(60);

/// Output tokens per second for `output_tokens` over `output_ms`; `None` when
/// either side cannot express a positive rate.
pub(crate) fn output_tps(output_tokens: i64, output_ms: i64) -> Option<f64> {
    (output_tokens > 0 && output_ms > 0).then(|| output_tokens as f64 * 1000.0 / output_ms as f64)
}

impl request_logs::Model {
    /// Output tokens per second: `output_tokens / output time`. Streaming
    /// requests use `output_ms`; non-streaming requests also include the wait
    /// for the first chunk (`ttft_ms`). `None` without timed output.
    pub(crate) fn output_tps(&self) -> Option<f64> {
        let output_tokens = i64::from(self.output_tokens?);
        let mut output_ms = i64::from(self.output_ms?);
        if !self.stream {
            output_ms += i64::from(self.ttft_ms?);
        }
        output_tps(output_tokens, output_ms)
    }
}

/// Data needed to create a request log in the `created` state.
#[derive(Clone, Debug, Default)]
pub struct CreatedLog {
    /// Previous request id when this request retries another one.
    pub parent_id: Option<HyUuid>,
    pub virtual_key_id: HyUuid,
    pub virtual_key_name: String,
    pub session_id: Option<String>,
    pub method: String,
    pub path: String,
    pub client_ip: Option<String>,
    pub user_agent: Option<String>,
    pub request_params: Option<RequestParams>,
}

/// Fields recorded when a request log enters the queued state.
#[derive(Clone, Debug, Default)]
pub struct QueuedLog {
    pub model: Option<String>,
    pub upstream_model: Option<String>,
    pub request_endpoint: Option<String>,
    pub upstream_endpoint: Option<String>,
    pub router_policy_id: Option<HyUuid>,
    pub router_policy_name: Option<String>,
    pub upstream_llm_id: Option<HyUuid>,
    pub upstream_llm_name: Option<String>,
    pub stream: bool,
    pub parse_ms: Option<i32>,
}

/// Fields recorded when a request log enters the awaked state.
#[derive(Clone, Debug, Default)]
pub struct AwakedLog {
    pub queue_ms: Option<i32>,
}

/// Fields recorded when a request log enters the sent state.
#[derive(Clone, Debug, Default)]
pub struct SentLog {
    pub send_ms: Option<i32>,
}

/// Fields recorded when a request log starts outputting.
#[derive(Clone, Debug, Default)]
pub struct OutputtingLog {
    pub ttft_ms: Option<i32>,
}

/// Fields recorded when a request log completes. `total_tokens` is generated
/// by the database and intentionally absent.
#[derive(Clone, Debug, Default)]
pub struct CompletedLog {
    pub status_code: Option<i32>,
    pub error: Option<String>,
    pub losses: Option<ConversionLosses>,
    pub stop_reason: Option<String>,
    pub input_tokens: Option<i32>,
    pub output_tokens: Option<i32>,
    pub cached_tokens: Option<i32>,
    /// Cost of this attempt in the global currency.
    pub cost: Option<Decimal>,
    pub output_ms: Option<i32>,
}

/// Request log list item; omits the detail-only fields (`session_id`,
/// `user_agent`, `request_params`, `losses`, `stop_reason`).
#[derive(Debug, PartialEq, Serialize)]
pub struct RequestLogListRespData {
    // create
    pub id: HyUuid,
    /// Previous request id when this request retries another one.
    pub parent_id: Option<HyUuid>,
    pub virtual_key_id: HyUuid,
    pub virtual_key_name: String,
    pub method: String,
    pub path: String,
    pub client_ip: Option<String>,
    pub status: Status,

    // queued
    pub model: Option<String>,
    pub upstream_model: Option<String>,
    pub request_endpoint: Option<String>,
    pub upstream_endpoint: Option<String>,
    pub router_policy_id: Option<HyUuid>,
    pub router_policy_name: Option<String>,
    pub upstream_llm_id: Option<HyUuid>,
    pub upstream_llm_name: Option<String>,
    pub stream: bool,
    pub parse_ms: Option<i32>,

    // awaked
    pub queue_ms: Option<i32>,

    // sent
    pub send_ms: Option<i32>,

    // outputting
    pub ttft_ms: Option<i32>,

    // complete
    pub status_code: Option<i32>,
    pub error: Option<String>,
    pub input_tokens: Option<i32>,
    pub output_tokens: Option<i32>,
    /// Output tokens per second; null without timed output.
    pub output_tps: Option<f64>,
    pub cached_tokens: Option<i32>,
    /// Cost of this attempt in the global currency, serialized as a decimal
    /// string.
    #[serde(with = "crate::core::entity::billing::option_amount_serde")]
    pub cost: Option<Decimal>,
    pub total_tokens: Option<i32>,
    pub output_ms: Option<i32>,
    pub total_ms: Option<i32>,

    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl From<request_logs::Model> for RequestLogListRespData {
    fn from(log: request_logs::Model) -> Self {
        let output_tps = log.output_tps();
        Self {
            id: log.id,
            parent_id: log.parent_id,
            virtual_key_id: log.virtual_key_id,
            virtual_key_name: log.virtual_key_name,
            method: log.method,
            path: log.path,
            client_ip: log.client_ip,
            status: log.status,
            model: log.model,
            upstream_model: log.upstream_model,
            request_endpoint: log.request_endpoint,
            upstream_endpoint: log.upstream_endpoint,
            router_policy_id: log.router_policy_id,
            router_policy_name: log.router_policy_name,
            upstream_llm_id: log.upstream_llm_id,
            upstream_llm_name: log.upstream_llm_name,
            stream: log.stream,
            parse_ms: log.parse_ms,
            queue_ms: log.queue_ms,
            send_ms: log.send_ms,
            ttft_ms: log.ttft_ms,
            status_code: log.status_code,
            error: log.error,
            input_tokens: log.input_tokens,
            output_tokens: log.output_tokens,
            output_tps,
            cached_tokens: log.cached_tokens,
            cost: log.cost,
            total_tokens: log.total_tokens,
            output_ms: log.output_ms,
            total_ms: log.total_ms,
            created_at: log.created_at,
            updated_at: log.updated_at,
        }
    }
}

/// Root request log together with its retry chain.
#[derive(Debug, Serialize)]
pub struct RequestLogListChain {
    #[serde(flatten)]
    pub log: RequestLogListRespData,
    /// Retries of this request, ordered from oldest to newest.
    pub chain: Vec<RequestLogListRespData>,
}

/// Detail of one request log, including its captured bodies.
#[derive(Debug, Serialize)]
pub struct RequestLogDetailRespData {
    #[serde(flatten)]
    pub log: request_logs::Model,
    /// Output tokens per second; null without timed output.
    pub output_tps: Option<f64>,
    /// Client request body from the root log of the retry chain, `None` when
    /// body logging was disabled.
    pub request_body: Option<String>,
    /// Response body sent to the client, `None` when body logging was
    /// disabled.
    pub response_body: Option<String>,
}

/// Optional filters accepted by `GET /request-logs`; every filter applies to
/// root logs, which are returned with their full retry chains.
#[derive(Debug, Default, Deserialize, Validate)]
pub struct RequestLogListQuery {
    /// Keep only roots whose lifecycle status is in the list.
    pub status: Option<Vec<Status>>,
    /// Inclusive lower bound of the root creation time (RFC3339).
    pub from: Option<DateTime<Utc>>,
    /// Exclusive upper bound of the root creation time (RFC3339).
    pub to: Option<DateTime<Utc>>,
    /// Whether the root has a recorded error.
    pub error: Option<bool>,
    /// Whether the root was converted from another protocol, that is its
    /// client and upstream endpoints differ.
    pub converted: Option<bool>,
    /// Whether the root recorded conversion losses.
    pub losses: Option<bool>,
    /// Keep only roots whose client-requested model is in the list.
    pub model: Option<Vec<String>>,
    pub virtual_key_id: Option<HyUuid>,
    pub upstream_llm_id: Option<HyUuid>,
    pub router_policy_id: Option<HyUuid>,
    /// Keep only roots whose client-requested endpoint is in the list.
    pub request_endpoint: Option<Vec<Endpoint>>,
    /// Keep only roots whose forwarded upstream endpoint is in the list.
    pub upstream_endpoint: Option<Vec<Endpoint>>,
    /// Keep only roots whose HTTP status code is in the list.
    pub status_code: Option<Vec<i32>>,
    /// Case-insensitive substring match on the session id.
    pub session_id: Option<String>,
    /// Case-insensitive substring match on the client IP.
    pub client_ip: Option<String>,
    /// `created_at` or `total_ms`, with an optional `-` prefix; default
    /// `-created_at`.
    pub sort: Option<String>,
}

/// Root request log list ordering parsed from [`RequestLogListQuery::sort`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RequestLogSort {
    CreatedAtAsc,
    CreatedAtDesc,
    TotalMsAsc,
    TotalMsDesc,
}

impl RequestLogListQuery {
    /// Normalize empty repeated filters to `None` so the SQL condition and the
    /// in-memory predicate share one "no filter" representation.
    pub fn normalized(mut self) -> Self {
        self.status = self.status.filter(|values| !values.is_empty());
        self.model = self.model.filter(|values| !values.is_empty());
        self.request_endpoint = self.request_endpoint.filter(|values| !values.is_empty());
        self.upstream_endpoint = self.upstream_endpoint.filter(|values| !values.is_empty());
        self.status_code = self.status_code.filter(|values| !values.is_empty());
        self
    }

    /// Root list ordering; unknown values fall back to `created_at`
    /// descending.
    pub(crate) fn sort(&self) -> RequestLogSort {
        match self.sort.as_deref() {
            Some("created_at") | Some("+created_at") => RequestLogSort::CreatedAtAsc,
            Some("total_ms") | Some("+total_ms") => RequestLogSort::TotalMsAsc,
            Some("-total_ms") => RequestLogSort::TotalMsDesc,
            _ => RequestLogSort::CreatedAtDesc,
        }
    }

    /// Whether cached (in-flight) root `log` matches every filter.
    pub fn matches(&self, log: &request_logs::Model) -> bool {
        if let Some(statuses) = &self.status
            && !statuses.contains(&log.status)
        {
            return false;
        }
        if let Some(from) = self.from
            && log.created_at < from
        {
            return false;
        }
        if let Some(to) = self.to
            && log.created_at > to
        {
            return false;
        }
        if let Some(expected) = self.error
            && log.error.is_some() != expected
        {
            return false;
        }
        if let Some(expected) = self.converted {
            let converted = log
                .request_endpoint
                .as_deref()
                .zip(log.upstream_endpoint.as_deref())
                .is_some_and(|(request, upstream)| request != upstream);
            if converted != expected {
                return false;
            }
        }
        if let Some(expected) = self.losses
            && log.losses.is_some() != expected
        {
            return false;
        }
        if let Some(models) = &self.model
            && !log
                .model
                .as_ref()
                .is_some_and(|model| models.contains(model))
        {
            return false;
        }
        if let Some(id) = self.virtual_key_id
            && log.virtual_key_id != id
        {
            return false;
        }
        if let Some(id) = self.upstream_llm_id
            && log.upstream_llm_id != Some(id)
        {
            return false;
        }
        if let Some(id) = self.router_policy_id
            && log.router_policy_id != Some(id)
        {
            return false;
        }
        if let Some(endpoints) = &self.request_endpoint
            && !endpoint_matches(log.request_endpoint.as_deref(), endpoints)
        {
            return false;
        }
        if let Some(endpoints) = &self.upstream_endpoint
            && !endpoint_matches(log.upstream_endpoint.as_deref(), endpoints)
        {
            return false;
        }
        if let Some(codes) = &self.status_code
            && !log.status_code.is_some_and(|code| codes.contains(&code))
        {
            return false;
        }
        if let Some(session_id) = &self.session_id
            && !ilike_matches(log.session_id.as_deref(), session_id)
        {
            return false;
        }
        if let Some(client_ip) = &self.client_ip
            && !ilike_matches(log.client_ip.as_deref(), client_ip)
        {
            return false;
        }
        true
    }
}

/// Whether `value` is one of the exact `endpoints`.
fn endpoint_matches(value: Option<&str>, endpoints: &[Endpoint]) -> bool {
    value.is_some_and(|value| endpoints.iter().any(|endpoint| endpoint.as_str() == value))
}

/// Case-insensitive substring match mirroring the SQL `ILIKE '%term%'`
/// filters.
fn ilike_matches(value: Option<&str>, term: &str) -> bool {
    value.is_some_and(|value| value.to_lowercase().contains(&term.to_lowercase()))
}

#[cfg(test)]
mod tests {
    use actix_cloud::chrono::DateTime;

    use super::*;

    fn model() -> request_logs::Model {
        let at = DateTime::from_timestamp(100, 0).unwrap();
        request_logs::Model {
            id: HyUuid::new(),
            virtual_key_id: HyUuid::new(),
            virtual_key_name: "vk".into(),
            status: Status::Completed,
            model: Some("m".into()),
            upstream_llm_id: Some(HyUuid::new()),
            router_policy_id: Some(HyUuid::new()),
            request_endpoint: Some("anthropic.messages".into()),
            upstream_endpoint: Some("anthropic.messages".into()),
            status_code: Some(200),
            session_id: Some("session".into()),
            client_ip: Some("1.2.3.4".into()),
            created_at: at,
            updated_at: at,
            ..Default::default()
        }
    }

    fn query() -> RequestLogListQuery {
        RequestLogListQuery::default()
    }

    #[test]
    fn output_tps_uses_the_output_window() {
        let mut log = model();
        log.stream = true;
        log.output_tokens = Some(20);
        log.output_ms = Some(1000);
        log.ttft_ms = Some(500);
        assert_eq!(log.output_tps(), Some(20.0));

        // Non-streaming adds the wait for the response body.
        log.stream = false;
        assert_eq!(log.output_tps(), Some(20_000.0 / 1500.0));

        log.output_tokens = Some(0);
        assert_eq!(log.output_tps(), None);

        log.output_tokens = Some(20);
        log.output_ms = None;
        assert_eq!(log.output_tps(), None);
    }

    #[test]
    fn empty_filters_match_and_empty_lists_are_ignored() {
        let log = model();
        assert!(query().matches(&log));
        let empty = RequestLogListQuery {
            status: Some(Vec::new()),
            model: Some(Vec::new()),
            request_endpoint: Some(Vec::new()),
            upstream_endpoint: Some(Vec::new()),
            status_code: Some(Vec::new()),
            ..Default::default()
        }
        .normalized();
        assert!(empty.status.is_none());
        assert!(empty.model.is_none());
        assert!(empty.request_endpoint.is_none());
        assert!(empty.upstream_endpoint.is_none());
        assert!(empty.status_code.is_none());
        assert!(empty.matches(&log));
    }

    #[test]
    fn matches_lifecycle_filters() {
        let log = model();
        assert!(
            RequestLogListQuery {
                status: Some(vec![Status::Completed]),
                ..Default::default()
            }
            .matches(&log)
        );
        assert!(
            !RequestLogListQuery {
                status: Some(vec![Status::Queued]),
                ..Default::default()
            }
            .matches(&log)
        );
        assert!(
            RequestLogListQuery {
                from: DateTime::from_timestamp(100, 0),
                to: DateTime::from_timestamp(100, 0),
                ..Default::default()
            }
            .matches(&log)
        );
        assert!(
            !RequestLogListQuery {
                from: DateTime::from_timestamp(101, 0),
                ..Default::default()
            }
            .matches(&log)
        );
        assert!(
            !RequestLogListQuery {
                to: DateTime::from_timestamp(99, 0),
                ..Default::default()
            }
            .matches(&log)
        );
    }

    #[test]
    fn matches_error_and_identity_filters() {
        let log = model();
        assert!(
            RequestLogListQuery {
                error: Some(false),
                ..Default::default()
            }
            .matches(&log)
        );
        assert!(
            !RequestLogListQuery {
                error: Some(true),
                ..Default::default()
            }
            .matches(&log)
        );
        assert!(
            RequestLogListQuery {
                converted: Some(false),
                losses: Some(false),
                ..Default::default()
            }
            .matches(&log)
        );
        assert!(
            !RequestLogListQuery {
                converted: Some(true),
                ..Default::default()
            }
            .matches(&log)
        );
        assert!(
            !RequestLogListQuery {
                losses: Some(true),
                ..Default::default()
            }
            .matches(&log)
        );
        assert!(
            RequestLogListQuery {
                model: Some(vec!["m".into()]),
                virtual_key_id: Some(log.virtual_key_id),
                upstream_llm_id: log.upstream_llm_id,
                router_policy_id: log.router_policy_id,
                request_endpoint: Some(vec![Endpoint::AnthropicMessages]),
                upstream_endpoint: Some(vec![Endpoint::AnthropicMessages]),
                status_code: Some(vec![200]),
                session_id: Some("session".into()),
                client_ip: Some("1.2.3.4".into()),
                ..Default::default()
            }
            .matches(&log)
        );
        assert!(
            !RequestLogListQuery {
                model: Some(vec!["other".into()]),
                ..Default::default()
            }
            .matches(&log)
        );
        assert!(
            !RequestLogListQuery {
                virtual_key_id: Some(HyUuid::new()),
                ..Default::default()
            }
            .matches(&log)
        );
        assert!(
            !RequestLogListQuery {
                upstream_llm_id: Some(HyUuid::new()),
                ..Default::default()
            }
            .matches(&log)
        );
        assert!(
            !RequestLogListQuery {
                router_policy_id: Some(HyUuid::new()),
                ..Default::default()
            }
            .matches(&log)
        );
        assert!(
            !RequestLogListQuery {
                request_endpoint: Some(vec![Endpoint::OpenAiChatCompletions]),
                ..Default::default()
            }
            .matches(&log)
        );
        assert!(
            !RequestLogListQuery {
                upstream_endpoint: Some(vec![Endpoint::OpenAiChatCompletions]),
                ..Default::default()
            }
            .matches(&log)
        );
        assert!(
            !RequestLogListQuery {
                status_code: Some(vec![500]),
                ..Default::default()
            }
            .matches(&log)
        );
        assert!(
            !RequestLogListQuery {
                session_id: Some("other".into()),
                ..Default::default()
            }
            .matches(&log)
        );
        assert!(
            !RequestLogListQuery {
                client_ip: Some("5.6.7.8".into()),
                ..Default::default()
            }
            .matches(&log)
        );
    }

    #[test]
    fn matches_session_and_ip_case_insensitive_substrings() {
        let log = model();
        for (session_id, client_ip) in [
            ("session", "1.2.3.4"),
            ("SESSION", "1.2.3.4"),
            ("essi", "2.3"),
            ("sess", "1.2"),
        ] {
            assert!(
                RequestLogListQuery {
                    session_id: Some(session_id.into()),
                    client_ip: Some(client_ip.into()),
                    ..Default::default()
                }
                .matches(&log),
                "session {session_id:?}, ip {client_ip:?}"
            );
        }
        // `%` and `_` are literals, matching the escaped SQL pattern.
        assert!(
            !RequestLogListQuery {
                session_id: Some("%".into()),
                ..Default::default()
            }
            .matches(&log)
        );
        // Logs without a session or client IP never match.
        let mut nulls = model();
        nulls.session_id = None;
        nulls.client_ip = None;
        assert!(
            !RequestLogListQuery {
                session_id: Some(String::new()),
                ..Default::default()
            }
            .matches(&nulls)
        );
    }

    #[test]
    fn matches_conversion_and_loss_filters() {
        let mut log = model();
        // Equal endpoints are native, missing ones never count as converted.
        assert!(
            RequestLogListQuery {
                converted: Some(false),
                ..Default::default()
            }
            .matches(&log)
        );
        log.request_endpoint = None;
        assert!(
            RequestLogListQuery {
                converted: Some(false),
                ..Default::default()
            }
            .matches(&log)
        );

        log.request_endpoint = Some("anthropic.messages".into());
        log.upstream_endpoint = Some("openai.chat_completions".into());
        assert!(
            RequestLogListQuery {
                converted: Some(true),
                ..Default::default()
            }
            .matches(&log)
        );
        assert!(
            !RequestLogListQuery {
                converted: Some(false),
                ..Default::default()
            }
            .matches(&log)
        );

        log.losses = Some(ConversionLosses(vec![nazgul::Loss {
            path: "/messages/0/content".to_owned(),
            kind: nazgul::LossKind::Dropped,
            description: "dropped".to_owned(),
            value: None,
        }]));
        assert!(
            RequestLogListQuery {
                converted: Some(true),
                losses: Some(true),
                ..Default::default()
            }
            .matches(&log)
        );
        assert!(
            !RequestLogListQuery {
                losses: Some(false),
                ..Default::default()
            }
            .matches(&log)
        );
    }

    #[test]
    fn parses_sort_options() {
        let sort = |value: &str| RequestLogListQuery {
            sort: Some(value.into()),
            ..Default::default()
        };
        assert_eq!(sort("created_at").sort(), RequestLogSort::CreatedAtAsc);
        assert_eq!(sort("+created_at").sort(), RequestLogSort::CreatedAtAsc);
        assert_eq!(sort("-created_at").sort(), RequestLogSort::CreatedAtDesc);
        assert_eq!(sort("total_ms").sort(), RequestLogSort::TotalMsAsc);
        assert_eq!(sort("+total_ms").sort(), RequestLogSort::TotalMsAsc);
        assert_eq!(sort("-total_ms").sort(), RequestLogSort::TotalMsDesc);
        assert_eq!(sort("bogus").sort(), RequestLogSort::CreatedAtDesc);
        assert_eq!(query().sort(), RequestLogSort::CreatedAtDesc);
    }

    #[test]
    fn deserializes_query_filters() {
        let query: RequestLogListQuery = serde_qs::Config::new(5, false)
            .deserialize_str(
                "status[]=completed&status[]=queued&model[]=m&model[]=n\
                 &request_endpoint[]=anthropic.messages\
                 &upstream_endpoint[]=openai.chat_completions\
                 &status_code[]=500&error=true&converted=true&losses=false\
                 &from=2026-11-24T00:00:00Z&to=2026-11-25T00:00:00Z\
                 &sort=created_at&session_id=sid&client_ip=1.2.3.4\
                 &virtual_key_id=00000000-0000-4000-8000-000000000001",
            )
            .unwrap();
        assert_eq!(query.status, Some(vec![Status::Completed, Status::Queued]));
        assert_eq!(query.model, Some(vec!["m".to_owned(), "n".to_owned()]));
        assert_eq!(
            query.request_endpoint,
            Some(vec![Endpoint::AnthropicMessages])
        );
        assert_eq!(
            query.upstream_endpoint,
            Some(vec![Endpoint::OpenAiChatCompletions])
        );
        assert_eq!(query.status_code, Some(vec![500]));
        assert_eq!(query.error, Some(true));
        assert_eq!(query.converted, Some(true));
        assert_eq!(query.losses, Some(false));
        assert!(query.from.is_some());
        assert!(query.to.is_some());
        assert!(query.virtual_key_id.is_some());
        assert_eq!(query.session_id.as_deref(), Some("sid"));
        assert_eq!(query.client_ip.as_deref(), Some("1.2.3.4"));
        assert_eq!(query.sort(), RequestLogSort::CreatedAtAsc);
    }
}
