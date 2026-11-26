use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    rc::Rc,
    sync::Arc,
};

use actix_cloud::{
    actix_web::{
        self, HttpMessage as _,
        body::MessageBody,
        dev::{ServiceRequest, ServiceResponse},
        error::{ErrorForbidden, ErrorInternalServerError, ErrorUnauthorized},
        http::header::{self, Header as _},
        middleware::Next,
        web::{Data, Query},
    },
    async_trait,
    chrono::Utc,
    request::Extension,
    router::{Checker, Router},
    state::GlobalState,
    tracing::{Span, error, field, info, warn},
    tracing_actix_web::{DefaultRootSpanBuilder, RootSpanBuilder, root_span},
};
use actix_cloud_extra::HyUuid;
use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::{
    config::Config,
    core::{
        auth::service::AuthService, cel::CelEngine, entity::billing::VirtualKeyQuota,
        gateway::Scheduler,
    },
    db::DBInfo,
};

/// Header carrying the trace id, echoed by the `request` middleware.
pub const TRACE_HEADER: &str = "x-trace-id";
/// Bearer token header, checked by [`AuthChecker`].
const AUTH_HEADER: &str = "Authorization";
/// API key header, accepted as an alternative to the bearer header.
const API_KEY_HEADER: &str = "x-api-key";

/// Return the given response from a handler.
#[macro_export]
macro_rules! finish {
    ($rsp:expr) => {
        return Ok($rsp)
    };
}

/// Return an empty success response.
#[macro_export]
macro_rules! finish_ok {
    () => {
        $crate::finish!(actix_cloud::response::JsonResponse::new(
            $crate::SauronResponse::Success
        ))
    };
}

/// Return a `201 Created` response with a location path and payload.
#[macro_export]
macro_rules! finish_created {
    ($path:expr, $rsp:expr) => {
        $crate::finish!(
            actix_cloud::response::JsonResponse::created($crate::SauronResponse::Success, $path)
                .json($rsp)
        );
    };
}

/// Return a success response carrying `$rsp` as json payload.
#[macro_export]
macro_rules! finish_data {
    ($rsp:expr) => {
        $crate::finish!(
            actix_cloud::response::JsonResponse::new($crate::SauronResponse::Success).json($rsp)
        )
    };
}

/// Return an error response built from a [`SauronResponse`] variant.
#[macro_export]
macro_rules! finish_err {
    ($rsp:path) => {
        $crate::finish!(actix_cloud::response::JsonResponse::new($rsp))
    };
}

/// Per-app shared data handed to every handler.
pub struct Sauron {
    pub config: Config,
    pub db: DBInfo,
    pub cel: CelEngine,
    pub scheduler: Scheduler,
}

/// Login token data cached in the memory db.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct TokenCache {
    pub vkid: Option<HyUuid>,
    pub level: UserLevel,
    /// Name of the virtual key, present for user-level tokens.
    #[serde(default)]
    pub vkname: Option<String>,
    /// Priority of the virtual key, passed to the scheduler.
    #[serde(default)]
    pub priority: i32,
    /// Spending limits and over-limit behavior of the virtual key.
    #[serde(default)]
    pub quota: VirtualKeyQuota,
}

/// Resolve the real client address.
///
/// When `proxy.enable` is set, the address is taken from the configured
/// reverse proxy headers instead of the tcp peer address. Missing or
/// malformed headers fall back to the peer address.
pub(crate) fn get_real_ip(req: &ServiceRequest) -> SocketAddr {
    let sauron = req.app_data::<Data<Sauron>>().unwrap();
    let peer = req
        .peer_addr()
        .unwrap_or_else(|| SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0));
    if !sauron.config.proxy.enable {
        return peer;
    }

    let Some(ip) = req
        .headers()
        .get(&sauron.config.proxy.ip_header)
        .and_then(|x| x.to_str().ok())
        .and_then(|x| x.parse::<IpAddr>().ok())
    else {
        warn!(peer = %peer, header = %sauron.config.proxy.ip_header, "invalid proxy ip header, fallback to peer address");
        return peer;
    };
    let port = sauron
        .config
        .proxy
        .port_header
        .as_ref()
        .and_then(|header| req.headers().get(header))
        .and_then(|x| x.to_str().ok())
        .and_then(|x| x.parse::<u16>().ok())
        .unwrap_or(0);
    SocketAddr::new(ip, port)
}

#[derive(Deserialize)]
struct LangQuery {
    lang: Option<String>,
}

/// Identify the request language: the `?lang=` query parameter first, then
/// the most preferred tag of the `Accept-Language` header.
///
/// `None` falls back to the default locale in `GlobalState`.
pub fn get_lang(req: &ServiceRequest) -> Option<String> {
    if let Ok(query) = Query::<LangQuery>::from_query(req.query_string())
        && let Some(lang) = query.lang.as_deref().filter(|x| !x.is_empty())
    {
        return Some(lang.to_owned());
    }
    match header::AcceptLanguage::parse(req).ok()?.preference() {
        header::Preference::Specific(tag) => Some(tag.as_str().to_owned()),
        header::Preference::Any => None,
    }
}

/// Marker for responses whose body must reach the client even when the
/// response is a server error.
///
/// Gateway proxy responses and rendered error envelopes set it; the error
/// middleware otherwise drops 5xx bodies to avoid exposing internals.
pub(crate) struct KeepErrorBody;

/// Log each request, and strip server error bodies so internal details are
/// not exposed to the client. Bodies marked with [`KeepErrorBody`] are kept.
pub async fn error_middleware(
    req: ServiceRequest,
    next: Next<impl MessageBody + 'static>,
) -> Result<ServiceResponse<impl MessageBody>, actix_web::Error> {
    let start_time = Utc::now();
    match next.call(req).await {
        Ok(rsp) => {
            let process_time = (Utc::now() - start_time).num_milliseconds();
            if let Some(error) = rsp.response().error() {
                error!(
                    code = rsp.status().as_u16(),
                    process_time,
                    error = %error.as_response_error(),
                    "HTTP Request"
                );
            } else {
                info!(code = rsp.status().as_u16(), process_time, "HTTP Request");
            }

            let keep_body = rsp.response().extensions().get::<KeepErrorBody>().is_some();
            let (req, rsp) = rsp.into_parts();
            if rsp.status().is_server_error() && !keep_body {
                Ok(ServiceResponse::new(req, rsp.drop_body()).map_into_left_body())
            } else {
                Ok(ServiceResponse::new(req, rsp).map_into_right_body())
            }
        }
        Err(e) => {
            let status = e.as_response_error().status_code();
            let process_time = (Utc::now() - start_time).num_milliseconds();
            error!(
                code = status.as_u16(),
                process_time,
                error = %e,
                "HTTP Request"
            );

            if status.is_server_error() {
                Err(ErrorInternalServerError(""))
            } else {
                Err(e)
            }
        }
    }
}

/// Root span builder, records request info and whether the caller is the admin.
pub struct TracingMiddleware;

impl RootSpanBuilder for TracingMiddleware {
    fn on_request_start(request: &ServiceRequest) -> Span {
        root_span!(
            request,
            ip = %get_real_ip(request),
            admin = field::Empty,
            vkid = field::Empty,
        )
    }

    fn on_request_end<B: MessageBody>(
        span: Span,
        outcome: &Result<ServiceResponse<B>, actix_web::Error>,
    ) {
        DefaultRootSpanBuilder::on_request_end(span, outcome);
    }
}

/// Request context prepared by [`AuthChecker::check_token`] and extracted by
/// handlers through [`actix_web::web::ReqData`].
#[derive(Serialize, Deserialize, Debug, Clone)]
pub(crate) struct Request {
    /// Login token data, [`UserLevel::Guest`] when the request has no valid token.
    pub(crate) token: TokenCache,
    pub(crate) extension: Arc<Extension>,
}

/// Access levels of a request, ordered from low to high.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Eq, Ord, Serialize, Deserialize)]
pub enum UserLevel {
    Guest = 0,
    User = 1,
    Admin = 2,
}

/// Route guard which requires the request token to match the given level;
/// the guest level accepts any caller.
struct AuthChecker {
    level: UserLevel,
}

impl AuthChecker {
    fn new(level: UserLevel) -> Self {
        Self { level }
    }

    /// Extract the login token from `Authorization: Bearer <token>`, falling
    /// back to the `x-api-key` header when it is absent or malformed.
    fn extract_token(headers: &header::HeaderMap) -> Option<&str> {
        headers
            .get(AUTH_HEADER)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| {
                let (scheme, token) = value.split_once(' ')?;
                scheme.eq_ignore_ascii_case("Bearer").then_some(token)
            })
            .or_else(|| {
                headers
                    .get(API_KEY_HEADER)
                    .and_then(|value| value.to_str().ok())
            })
            .filter(|token| !token.is_empty())
    }

    /// Parse the login token (if any), look it up in the memory db and store
    /// the result as [`Request`].
    ///
    /// Returns the caller's level, [`UserLevel::Guest`] for anonymous, invalid
    /// or malformed tokens.
    async fn check_token(req: &mut ServiceRequest) -> Result<UserLevel> {
        let sauron = req.app_data::<Data<Sauron>>().unwrap();
        let global = req.app_data::<Data<GlobalState>>().unwrap();
        let token = Self::extract_token(req.headers());
        let span = Span::current();
        let mut req_ext = Request {
            token: TokenCache {
                level: UserLevel::Guest,
                vkid: None,
                vkname: None,
                priority: 0,
                quota: VirtualKeyQuota::default(),
            },
            extension: req.extensions().get::<Arc<Extension>>().unwrap().to_owned(),
        };
        let auth = AuthService::new(&sauron.db.conn, global.memorydb.clone());
        if let Some(token) = token
            && let Some(cache) = auth.check_token(token).await?
        {
            req_ext.token = cache;
        }
        span.record("admin", req_ext.token.level == UserLevel::Admin);
        span.record("vkid", req_ext.token.vkid.as_ref().map(|x| x.to_string()));
        let ret = req_ext.token.level;
        req.extensions_mut().insert(req_ext);
        Ok(ret)
    }
}

#[async_trait(?Send)]
impl Checker for AuthChecker {
    async fn check(&self, req: &mut ServiceRequest) -> Result<(), actix_web::Error> {
        let level = Self::check_token(req)
            .await
            .map_err(ErrorInternalServerError)?;
        // Levels match exactly by design: `Admin` does not imply `User`.
        if self.level == UserLevel::Guest || self.level == level {
            Ok(())
        } else if level == UserLevel::Guest {
            // RFC 6750 (Bearer): advertise the scheme on 401 responses.
            let mut err = ErrorUnauthorized("authentication required");
            err.add_response_mapper(|mut res| {
                res.headers_mut().insert(
                    header::WWW_AUTHENTICATE,
                    header::HeaderValue::from_static("Bearer"),
                );
                res
            });
            Err(err)
        } else {
            Err(ErrorForbidden("permission denied"))
        }
    }
}

pub fn new_admin_checker() -> Option<Rc<dyn Checker>> {
    Some(Rc::new(AuthChecker::new(UserLevel::Admin)))
}

pub fn new_user_checker() -> Option<Rc<dyn Checker>> {
    Some(Rc::new(AuthChecker::new(UserLevel::User)))
}

pub fn new_guest_checker() -> Option<Rc<dyn Checker>> {
    Some(Rc::new(AuthChecker::new(UserLevel::Guest)))
}

/// Route table of `/api`, mounted by [`crate::cmd::run`].
pub fn new_api() -> Vec<Router> {
    let mut router = Vec::new();
    router.extend(crate::core::new_api());
    router
}

#[cfg(test)]
mod tests {
    use actix_cloud::actix_web::http::header::{HeaderMap, HeaderName, HeaderValue};

    use super::AuthChecker;

    fn header_map(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in pairs {
            headers.insert(
                HeaderName::from_bytes(name.as_bytes()).unwrap(),
                value.parse::<HeaderValue>().unwrap(),
            );
        }
        headers
    }

    #[test]
    fn extracts_bearer_token() {
        let headers = header_map(&[("authorization", "Bearer token")]);
        assert_eq!(AuthChecker::extract_token(&headers), Some("token"));
        let headers = header_map(&[("authorization", "bearer token")]);
        assert_eq!(AuthChecker::extract_token(&headers), Some("token"));
    }

    #[test]
    fn falls_back_to_api_key() {
        let headers = header_map(&[("x-api-key", "key")]);
        assert_eq!(AuthChecker::extract_token(&headers), Some("key"));
        let headers = header_map(&[("authorization", "Basic token"), ("x-api-key", "key")]);
        assert_eq!(AuthChecker::extract_token(&headers), Some("key"));
    }

    #[test]
    fn prefers_authorization() {
        let headers = header_map(&[("authorization", "Bearer token"), ("x-api-key", "key")]);
        assert_eq!(AuthChecker::extract_token(&headers), Some("token"));
    }

    #[test]
    fn rejects_empty_tokens() {
        assert_eq!(
            AuthChecker::extract_token(&header_map(&[("authorization", "Bearer ")])),
            None
        );
        assert_eq!(
            AuthChecker::extract_token(&header_map(&[("x-api-key", "")])),
            None
        );
        assert_eq!(AuthChecker::extract_token(&HeaderMap::new()), None);
    }
}
