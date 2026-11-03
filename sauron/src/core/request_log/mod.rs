pub mod api;
mod repo;
pub mod service;

use actix_cloud::chrono::{DateTime, Utc};
use actix_cloud_extra::{HyUuid, macros::partial_entity};
use serde::{Deserialize, Serialize};
use validator::Validate;

use crate::core::entity::request_logs;

/// Data of a new request log entry.
#[derive(Default)]
pub struct NewRequestLog {
    pub id: HyUuid,
    pub parent_id: Option<HyUuid>,
    pub virtual_key_id: HyUuid,
    pub virtual_key_name: String,
    pub session_id: Option<String>,
    pub method: String,
    pub path: String,
    pub request_params: Option<String>,
    pub model: Option<String>,
    pub upstream_model: Option<String>,
    pub provider: Option<String>,
    pub router_policy_id: Option<HyUuid>,
    pub router_policy_name: Option<String>,
    pub upstream_llm_id: Option<HyUuid>,
    pub upstream_llm_name: Option<String>,
    pub status: request_logs::Status,
    pub status_code: Option<i32>,
    pub error: Option<String>,
    pub timings: AttemptTimings,
    pub client_ip: Option<String>,
    pub user_agent: Option<String>,
}

/// Phase timings of one upstream attempt.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AttemptTimings {
    pub parse_ms: i32,
    pub queue_ms: i32,
    pub send_ms: i32,
    pub ttft_ms: i32,
    pub output_ms: i32,
}

impl AttemptTimings {
    /// Total time, exactly the sum of the five phases.
    pub fn total_ms(self) -> i32 {
        let total = i64::from(self.parse_ms)
            + i64::from(self.queue_ms)
            + i64::from(self.send_ms)
            + i64::from(self.ttft_ms)
            + i64::from(self.output_ms);
        total.clamp(0, i64::from(i32::MAX)) as i32
    }

    /// Timings for a request without an upstream attempt: everything is
    /// attributed to `parse_ms`.
    pub fn root_only(parse_ms: i32) -> Self {
        Self {
            parse_ms,
            ..Self::default()
        }
    }
}

/// Filters accepted by `GET /request-logs`.
#[derive(Debug, Validate, Deserialize)]
pub struct RequestLogListQuery {
    /// Keep only records of this virtual key.
    pub virtual_key_id: Option<HyUuid>,
    /// Keep only records handled by this upstream LLM.
    pub upstream_llm_id: Option<HyUuid>,
    /// Keep only records handled by this router policy.
    pub router_policy_id: Option<HyUuid>,
    /// Keep only records in this lifecycle state.
    pub status: Option<request_logs::Status>,
    /// Keep only records requesting this model.
    pub model: Option<String>,
}

/// Query accepted by `DELETE /request-logs`.
#[derive(Debug, Validate, Deserialize)]
pub struct RequestLogDeleteQuery {
    /// Delete records created before this RFC3339 timestamp; all records when
    /// omitted.
    pub before: Option<DateTime<Utc>>,
}

/// Request log summary returned by `GET /request-logs`.
#[partial_entity(request_logs::Model)]
#[derive(Debug, Serialize)]
pub struct RequestLogListRespData {
    pub id: HyUuid,
    pub parent_id: Option<HyUuid>,
    pub virtual_key_id: HyUuid,
    pub virtual_key_name: String,
    pub session_id: Option<String>,
    pub method: String,
    pub path: String,
    pub model: Option<String>,
    pub upstream_model: Option<String>,
    pub provider: Option<String>,
    pub router_policy_id: Option<HyUuid>,
    pub router_policy_name: Option<String>,
    pub upstream_llm_id: Option<HyUuid>,
    pub upstream_llm_name: Option<String>,
    pub status: request_logs::Status,
    pub status_code: Option<i32>,
    pub error: Option<String>,
    pub stream: bool,
    pub input_tokens: Option<i32>,
    pub output_tokens: Option<i32>,
    pub cached_tokens: Option<i32>,
    pub total_tokens: Option<i32>,
    pub parse_ms: Option<i32>,
    pub queue_ms: Option<i32>,
    pub send_ms: Option<i32>,
    pub ttft_ms: Option<i32>,
    pub output_ms: Option<i32>,
    pub total_ms: Option<i32>,
    pub client_ip: Option<String>,
    pub user_agent: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Request log list item with its retry chain.
#[derive(Debug, Serialize)]
pub struct RequestLogListChain {
    #[serde(flatten)]
    pub log: RequestLogListRespData,
    /// Retries of this request, ordered from oldest to newest.
    pub chain: Vec<RequestLogListRespData>,
}

/// Full request log, including the raw bodies stored separately.
#[derive(Debug, Serialize)]
pub struct RequestLogDetailRespData {
    #[serde(flatten)]
    pub log: request_logs::Model,
    pub request_body: Option<String>,
    pub response_body: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::AttemptTimings;

    #[test]
    fn total_is_exact_sum() {
        let timings = AttemptTimings {
            parse_ms: 1,
            queue_ms: 2,
            send_ms: 3,
            ttft_ms: 4,
            output_ms: 5,
        };
        assert_eq!(timings.total_ms(), 15);
    }

    #[test]
    fn root_only_attributes_everything_to_parse() {
        let timings = AttemptTimings::root_only(42);
        assert_eq!(timings.total_ms(), 42);
        assert_eq!(timings.parse_ms, 42);
        assert_eq!(timings.queue_ms, 0);
        assert_eq!(timings.send_ms, 0);
        assert_eq!(timings.ttft_ms, 0);
        assert_eq!(timings.output_ms, 0);
    }
}
