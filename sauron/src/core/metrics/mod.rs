//! Dedicated Prometheus metrics endpoint.
//!
//! `GET /metrics` is guarded by a bearer token stored in the `metrics.token`
//! setting rather than by a virtual key; an empty token disables the endpoint.

pub mod api;
mod service;

use actix_cloud::{
    actix_web::{
        Error,
        dev::ServiceRequest,
        error::{ErrorInternalServerError, ErrorNotFound},
        web::Data,
    },
    async_trait,
    router::Checker,
    state::GlobalState,
};

use crate::{
    api::{Sauron, extract_token, unauthorized_bearer},
    core::setting::{METRICS_TOKEN, service::SettingService},
};

/// Route guard for `/metrics`.
pub(crate) struct MetricsChecker;

#[async_trait(?Send)]
impl Checker for MetricsChecker {
    async fn check(&self, req: &mut ServiceRequest) -> Result<(), Error> {
        let sauron = req
            .app_data::<Data<Sauron>>()
            .ok_or_else(|| ErrorInternalServerError("missing app state"))?;
        let global = req
            .app_data::<Data<GlobalState>>()
            .ok_or_else(|| ErrorInternalServerError("missing app state"))?;
        let configured = SettingService::new(&sauron.db.conn)
            .get_cached(&global.memorydb, &METRICS_TOKEN)
            .await
            .map_err(ErrorInternalServerError)?;
        if configured.is_empty() {
            // Keep the endpoint hidden until an administrator enables it.
            return Err(ErrorNotFound("metrics endpoint disabled"));
        }
        if token_matches(&configured, extract_token(req.headers())) {
            Ok(())
        } else {
            Err(unauthorized_bearer("invalid metrics token"))
        }
    }
}

/// Whether the presented token matches the configured one. The caller handles
/// an empty configuration as "disabled" before calling this.
fn token_matches(configured: &str, presented: Option<&str>) -> bool {
    presented == Some(configured)
}

#[cfg(test)]
mod tests {
    use super::token_matches;

    #[test]
    fn token_matching_requires_the_exact_value() {
        assert!(!token_matches("secret", None));
        assert!(!token_matches("secret", Some("other")));
        assert!(token_matches("secret", Some("secret")));
    }
}
