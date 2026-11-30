use std::rc::Rc;

use actix_cloud::{
    actix_web::{Route, middleware::from_fn, web},
    router::{Checker, Router},
};
use actix_cloud_extra::utils::StringUtil as _;
use sea_orm::{
    ColumnTrait,
    sea_query::{Alias, ExprTrait, SimpleExpr, extension::postgres::PgExpr},
};

use crate::{
    api::{new_admin_checker, new_guest_checker, new_user_checker},
    core::entity::ModelSchemas,
};

/// `last_error` value of a policy or upstream whose state is unknown.
pub(crate) const LAST_ERROR_UNKNOWN: &str = "Unknown";

/// Timeout of the admin schema-fetch endpoints, in seconds.
pub(crate) const SCHEMA_FETCH_TIMEOUT_SECS: i32 = 10;

/// Maximum length of an upstream LLM or MCP name, in characters.
pub(crate) const UPSTREAM_MAX_LEN: u64 = 256;

/// Maximum length of an upstream LLM or MCP URL, in characters.
pub(crate) const UPSTREAM_URL_MAX_LEN: u64 = 2048;

/// Build the HTTP client used by admin schema-fetch endpoints.
pub(crate) fn schema_client() -> reqwest::Result<reqwest::Client> {
    http_client_with(SCHEMA_FETCH_TIMEOUT_SECS, SCHEMA_FETCH_TIMEOUT_SECS)
}

/// Build an HTTP client with explicit idle and total timeouts, in seconds.
/// Redirects are disabled.
pub(crate) fn http_client_with(
    idle_timeout: i32,
    timeout: i32,
) -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .read_timeout(std::time::Duration::from_secs(idle_timeout as u64))
        .timeout(std::time::Duration::from_secs(timeout as u64))
        .redirect(reqwest::redirect::Policy::none())
        .build()
}

/// Parse `url` as an absolute HTTP(S) URL for server-side fetches.
pub(crate) fn parse_http_url(url: &str) -> Result<reqwest::Url, String> {
    let url = url.trim();
    if url.is_empty() {
        return Err("url must not be empty".to_owned());
    }
    let parsed = reqwest::Url::parse(url).map_err(|err| err.to_string())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("url must use the http or https scheme".to_owned());
    }
    Ok(parsed)
}

/// Truncate `value` to at most `max` characters.
pub(crate) fn truncate_chars(value: &str, max: usize) -> String {
    match value.char_indices().nth(max) {
        Some((index, _)) => value[..index].to_owned(),
        None => value.to_owned(),
    }
}

/// Reject upstream LLM names containing `.`, because router policy targets
/// split `<upstream>.<model>` at the first `.` and such a name could never be
/// targeted.
pub(crate) fn validate_upstream_name(name: &str) -> Result<(), validator::ValidationError> {
    if name.contains('.') {
        return Err(validator::ValidationError::new("upstream_name_dot")
            .with_message("upstream name must not contain '.'".into()));
    }
    Ok(())
}

/// Validate that every model schema is keyed by its own model id, because the
/// schema `id` is exposed by the admin and model lists.
pub(crate) fn validate_model_schema(
    schema: &ModelSchemas,
) -> Result<(), validator::ValidationError> {
    for (key, value) in &schema.0 {
        if key != &value.id {
            return Err(
                validator::ValidationError::new("model_schema_id_mismatch").with_message(
                    format!("model schema key `{key}` must equal id `{}`", value.id).into(),
                ),
            );
        }
    }
    Ok(())
}

/// Combine search terms into one expression: whitespace separates OR groups,
/// `+` joins adjacent terms with AND. `None` when `query` has no term.
pub(crate) fn ilike_query<F>(query: &str, mut term_expr: F) -> Option<SimpleExpr>
where
    F: FnMut(&str) -> SimpleExpr,
{
    let mut groups = parse_query(query)?.into_iter().filter_map(|terms| {
        let mut terms = terms.into_iter();
        let first = terms.next()?;
        Some(terms.fold(term_expr(first), |expr, term| expr.and(term_expr(term))))
    });
    let first = groups.next()?;
    Some(groups.fold(first, |expr, group| expr.or(group)))
}

/// Parse a search query into whitespace-separated OR groups of terms.
///
/// `+` joins adjacent terms with AND, separators collapse, and leading or
/// trailing separators are ignored.
fn parse_query(query: &str) -> Option<Vec<Vec<&str>>> {
    /// Append `word` to the current AND group, starting a new OR group first
    /// unless a `+` joined it to the previous word.
    fn push_word<'a>(
        groups: &mut Vec<Vec<&'a str>>,
        group: &mut Vec<&'a str>,
        pending_and: &mut bool,
        word: &'a str,
    ) {
        if !*pending_and && !group.is_empty() {
            groups.push(std::mem::take(group));
        }
        group.push(word);
        *pending_and = false;
    }

    let mut groups = Vec::new();
    let mut group = Vec::new();
    let mut pending_and = false;
    let mut start = None;
    for (index, ch) in query.char_indices() {
        if ch == '+' || ch.is_whitespace() {
            if let Some(start) = start.take() {
                push_word(
                    &mut groups,
                    &mut group,
                    &mut pending_and,
                    &query[start..index],
                );
            }
            if ch == '+' {
                pending_and = true;
            }
        } else if start.is_none() {
            start = Some(index);
        }
    }
    if let Some(start) = start {
        push_word(&mut groups, &mut group, &mut pending_and, &query[start..]);
    }
    if !group.is_empty() {
        groups.push(group);
    }
    (!groups.is_empty()).then_some(groups)
}

/// Build `expr ILIKE '%<term>%'` for one search term.
pub(crate) fn ilike_expr(expr: SimpleExpr, term: &str) -> SimpleExpr {
    // PostgreSQL's default LIKE escape character is the backslash used by
    // `like_escape`. An explicit ESCAPE clause cannot be used: sea-query 1.0
    // only drops the parentheses around it for LIKE, producing invalid
    // `col ILIKE (pattern ESCAPE E'\\')` SQL.
    expr.ilike(ilike_pattern(term))
}

/// Build `col ILIKE '%<term>%'` for one search term.
pub(crate) fn ilike_term<T>(col: &T, term: &str) -> SimpleExpr
where
    T: ColumnTrait,
{
    ilike_expr(SimpleExpr::col(col.as_column_ref()), term)
}

/// Build `col::text ILIKE '%<term>%'` for one search term, so UUID ids can be
/// searched with the same `q` grammar as names.
pub(crate) fn ilike_id<T>(col: &T, term: &str) -> SimpleExpr
where
    T: ColumnTrait,
{
    ilike_expr(
        SimpleExpr::col(col.as_column_ref()).cast_as(Alias::new("text")),
        term,
    )
}

/// Escape `term` and wrap it in `%` wildcards for a case-insensitive `LIKE`.
fn ilike_pattern(term: &str) -> String {
    format!("%{}%", term.like_escape())
}

/// Build a JSONB key match expression for one term.
pub(crate) fn json_key_term_expr<T>(col: &T, term: &str) -> SimpleExpr
where
    T: ColumnTrait,
{
    SimpleExpr::cust_with_exprs(
        "EXISTS (SELECT 1 FROM jsonb_object_keys($1) AS model_key \
         WHERE model_key ILIKE $2)",
        [
            SimpleExpr::col(col.as_column_ref()),
            SimpleExpr::val(ilike_pattern(term)),
        ],
    )
}

pub mod auth;
pub mod billing;
mod cache;
pub mod cel;
pub mod conversion;
pub mod entity;
pub mod gateway;
pub mod mcp_gateway;
pub mod mcp_log;
pub mod metrics;
pub mod request_log;
pub mod route_cache;
pub mod router_policy;
pub mod setting;
pub mod statistics;
pub mod upstream_health;
pub mod upstream_limit;
pub mod upstream_llm;
pub mod upstream_mcp;
pub mod virtual_key;

pub fn new_api() -> Vec<Router> {
    let guest = new_guest_checker();
    let admin = new_admin_checker();
    vec![
        Router {
            path: "/signin".into(),
            route: web::post().to(auth::api::signin),
            checker: guest,
        },
        Router {
            path: "/settings".into(),
            route: web::get().to(setting::api::get_settings),
            checker: admin.clone(),
        },
        Router {
            path: "/settings".into(),
            route: web::put().to(setting::api::update_settings),
            checker: admin.clone(),
        },
        Router {
            path: "/request-logs".into(),
            route: web::get().to(request_log::api::get_request_logs),
            checker: admin.clone(),
        },
        Router {
            path: "/request-logs/{id}".into(),
            route: web::get().to(request_log::api::get_request_log),
            checker: admin.clone(),
        },
        Router {
            path: "/statistics/requests/summary".into(),
            route: web::get().to(statistics::api::get_summary),
            checker: admin.clone(),
        },
        Router {
            path: "/statistics/requests/upstreams".into(),
            route: web::get().to(statistics::api::get_upstreams),
            checker: admin.clone(),
        },
        Router {
            path: "/statistics/requests/virtual-keys".into(),
            route: web::get().to(statistics::api::get_virtual_keys),
            checker: admin.clone(),
        },
        Router {
            path: "/statistics/requests/series".into(),
            route: web::get().to(statistics::api::get_series),
            checker: admin.clone(),
        },
        Router {
            path: "/statistics/mcps/summary".into(),
            route: web::get().to(statistics::api::get_mcp_summary),
            checker: admin.clone(),
        },
        Router {
            path: "/statistics/mcps/upstreams".into(),
            route: web::get().to(statistics::api::get_mcp_upstreams),
            checker: admin.clone(),
        },
        Router {
            path: "/statistics/mcps/virtual-keys".into(),
            route: web::get().to(statistics::api::get_mcp_virtual_keys),
            checker: admin.clone(),
        },
        Router {
            path: "/statistics/mcps/tools".into(),
            route: web::get().to(statistics::api::get_mcp_tools),
            checker: admin.clone(),
        },
        Router {
            path: "/statistics/mcps/series".into(),
            route: web::get().to(statistics::api::get_mcp_series),
            checker: admin.clone(),
        },
        Router {
            path: "/statistics/scheduler/summary".into(),
            route: web::get().to(statistics::api::get_scheduler_summary),
            checker: admin.clone(),
        },
        Router {
            path: "/statistics/scheduler/upstreams".into(),
            route: web::get().to(statistics::api::get_scheduler_upstreams),
            checker: admin.clone(),
        },
        Router {
            path: "/statistics/scheduler/series".into(),
            route: web::get().to(statistics::api::get_scheduler_series),
            checker: admin.clone(),
        },
        Router {
            path: "/router-policies".into(),
            route: web::get().to(router_policy::api::get_router_policies),
            checker: admin.clone(),
        },
        Router {
            path: "/router-policies".into(),
            route: web::post().to(router_policy::api::create_router_policy),
            checker: admin.clone(),
        },
        Router {
            path: "/router-policies/batch-delete".into(),
            route: web::post().to(router_policy::api::batch_delete_router_policies),
            checker: admin.clone(),
        },
        Router {
            path: "/router-policies/check-cel".into(),
            route: web::post().to(router_policy::api::check_router_policy_cel),
            checker: admin.clone(),
        },
        Router {
            path: "/router-policies/{id}".into(),
            route: web::get().to(router_policy::api::get_router_policy),
            checker: admin.clone(),
        },
        Router {
            path: "/router-policies/{id}".into(),
            route: web::patch().to(router_policy::api::update_router_policy),
            checker: admin.clone(),
        },
        Router {
            path: "/router-policies/{id}".into(),
            route: web::delete().to(router_policy::api::delete_router_policy),
            checker: admin.clone(),
        },
        Router {
            path: "/upstream-llms".into(),
            route: web::get().to(upstream_llm::api::get_upstream_llms),
            checker: admin.clone(),
        },
        Router {
            path: "/upstream-llms".into(),
            route: web::post().to(upstream_llm::api::create_upstream_llm),
            checker: admin.clone(),
        },
        Router {
            path: "/upstream-llms/batch-delete".into(),
            route: web::post().to(upstream_llm::api::batch_delete_upstream_llms),
            checker: admin.clone(),
        },
        Router {
            path: "/upstream-llms/batch-create".into(),
            route: web::post().to(upstream_llm::api::batch_create_upstream_llms),
            checker: admin.clone(),
        },
        Router {
            path: "/upstream-llms/batch-update".into(),
            route: web::patch().to(upstream_llm::api::batch_update_upstream_llms),
            checker: admin.clone(),
        },
        Router {
            path: "/upstream-llms/schema".into(),
            route: web::post().to(upstream_llm::api::get_upstream_llm_schema),
            checker: admin.clone(),
        },
        Router {
            path: "/upstream-llms/{id}/test".into(),
            route: web::post().to(upstream_llm::api::test_upstream_llm),
            checker: admin.clone(),
        },
        Router {
            path: "/upstream-llms/{id}/reset-usage".into(),
            route: web::post().to(upstream_llm::api::reset_upstream_llm_usage),
            checker: admin.clone(),
        },
        Router {
            path: "/upstream-llms/{id}".into(),
            route: web::get().to(upstream_llm::api::get_upstream_llm),
            checker: admin.clone(),
        },
        Router {
            path: "/upstream-llms/{id}".into(),
            route: web::patch().to(upstream_llm::api::update_upstream_llm),
            checker: admin.clone(),
        },
        Router {
            path: "/upstream-llms/{id}".into(),
            route: web::delete().to(upstream_llm::api::delete_upstream_llm),
            checker: admin.clone(),
        },
        Router {
            path: "/upstream-mcps".into(),
            route: web::get().to(upstream_mcp::api::get_upstream_mcps),
            checker: admin.clone(),
        },
        Router {
            path: "/upstream-mcps".into(),
            route: web::post().to(upstream_mcp::api::create_upstream_mcp),
            checker: admin.clone(),
        },
        Router {
            path: "/upstream-mcps/batch-delete".into(),
            route: web::post().to(upstream_mcp::api::batch_delete_upstream_mcps),
            checker: admin.clone(),
        },
        Router {
            path: "/upstream-mcps/schema".into(),
            route: web::post().to(upstream_mcp::api::get_upstream_mcp_schema),
            checker: admin.clone(),
        },
        Router {
            path: "/upstream-mcps/{id}/test".into(),
            route: web::post().to(upstream_mcp::api::test_upstream_mcp),
            checker: admin.clone(),
        },
        Router {
            path: "/upstream-mcps/{id}".into(),
            route: web::get().to(upstream_mcp::api::get_upstream_mcp),
            checker: admin.clone(),
        },
        Router {
            path: "/upstream-mcps/{id}".into(),
            route: web::patch().to(upstream_mcp::api::update_upstream_mcp),
            checker: admin.clone(),
        },
        Router {
            path: "/upstream-mcps/{id}".into(),
            route: web::delete().to(upstream_mcp::api::delete_upstream_mcp),
            checker: admin.clone(),
        },
        Router {
            path: "/mcp-logs".into(),
            route: web::get().to(mcp_log::api::get_mcp_logs),
            checker: admin.clone(),
        },
        Router {
            path: "/mcp-logs/{id}".into(),
            route: web::get().to(mcp_log::api::get_mcp_log),
            checker: admin.clone(),
        },
        Router {
            path: "/virtual-keys".into(),
            route: web::get().to(virtual_key::api::get_virtual_keys),
            checker: admin.clone(),
        },
        Router {
            path: "/virtual-keys".into(),
            route: web::post().to(virtual_key::api::create_virtual_key),
            checker: admin.clone(),
        },
        Router {
            path: "/virtual-keys/batch-delete".into(),
            route: web::post().to(virtual_key::api::batch_delete_virtual_keys),
            checker: admin.clone(),
        },
        Router {
            path: "/virtual-keys/{id}/reset-usage".into(),
            route: web::post().to(virtual_key::api::reset_virtual_key_usage),
            checker: admin.clone(),
        },
        Router {
            path: "/virtual-keys/{id}/router-policies".into(),
            route: web::get().to(virtual_key::api::get_virtual_key_router_policies),
            checker: admin.clone(),
        },
        Router {
            path: "/virtual-keys/{id}/router-policies".into(),
            route: web::post().to(virtual_key::api::add_virtual_key_router_policies),
            checker: admin.clone(),
        },
        Router {
            path: "/virtual-keys/{id}/router-policies/batch-delete".into(),
            route: web::post().to(virtual_key::api::batch_delete_virtual_key_router_policies),
            checker: admin.clone(),
        },
        Router {
            path: "/virtual-keys/{vkid}/router-policies/{rpid}".into(),
            route: web::delete().to(virtual_key::api::delete_virtual_key_router_policy),
            checker: admin.clone(),
        },
        Router {
            path: "/virtual-keys/{id}/mcp-tools".into(),
            route: web::get().to(virtual_key::api::get_virtual_key_mcp_tools),
            checker: admin.clone(),
        },
        Router {
            path: "/virtual-keys/{id}/mcp-tools".into(),
            route: web::post().to(virtual_key::api::add_virtual_key_mcp_tools),
            checker: admin.clone(),
        },
        Router {
            path: "/virtual-keys/{id}/mcp-tools/batch-delete".into(),
            route: web::post().to(virtual_key::api::batch_delete_virtual_key_mcp_tools),
            checker: admin.clone(),
        },
        Router {
            path: "/virtual-keys/{id}".into(),
            route: web::get().to(virtual_key::api::get_virtual_key),
            checker: admin.clone(),
        },
        Router {
            path: "/virtual-keys/{id}".into(),
            route: web::patch().to(virtual_key::api::update_virtual_key),
            checker: admin.clone(),
        },
        Router {
            path: "/virtual-keys/{id}".into(),
            route: web::delete().to(virtual_key::api::delete_virtual_key),
            checker: admin,
        },
    ]
}

/// Gateway routes mounted at the application root. LLM endpoints and
/// `/mcp/{name}` are authenticated by virtual keys; LLM endpoints are also
/// mounted with the `/v1` prefix. `/metrics` uses the dedicated token from the
/// `metrics.token` setting instead.
pub fn new_gateway_api() -> Vec<Router> {
    let user = new_user_checker();
    let mut routers = Vec::new();
    routers.push(Router {
        path: "/metrics".into(),
        route: web::get().to(metrics::api::get_metrics),
        checker: Some(Rc::new(metrics::MetricsChecker)),
    });
    push_gateway_routes(&mut routers, &user, "/openai", "models", || {
        web::get().to(gateway::api::list_models)
    });
    push_gateway_routes(&mut routers, &user, "/anthropic", "models", || {
        web::get().to(gateway::api::list_models)
    });
    push_gateway_routes(&mut routers, &user, "/anthropic", "messages", || {
        web::post().to(gateway::api::anthropic_messages)
    });
    push_gateway_routes(
        &mut routers,
        &user,
        "/anthropic",
        "messages/count_tokens",
        || web::post().to(gateway::api::anthropic_count_tokens),
    );
    push_gateway_routes(&mut routers, &user, "/openai", "chat/completions", || {
        web::post().to(gateway::api::openai_chat_completions)
    });
    push_gateway_routes(&mut routers, &user, "/openai", "responses", || {
        web::post().to(gateway::api::openai_responses)
    });
    routers.push(Router {
        path: "/mcp/{name}".into(),
        route: web::route().to(mcp_gateway::api::mcp_gateway),
        checker: user.clone(),
    });
    // Accept clients that configure the endpoint with a trailing slash.
    routers.push(Router {
        path: "/mcp/{name}/".into(),
        route: web::route().to(mcp_gateway::api::mcp_gateway),
        checker: user.clone(),
    });
    push_gateway_fallback(&mut routers, &user, "/openai");
    push_gateway_fallback(&mut routers, &user, "/anthropic");
    routers
}

/// Register `route` at `{prefix}/{suffix}` and `{prefix}/v1/{suffix}`.
fn push_gateway_routes<F>(
    routers: &mut Vec<Router>,
    checker: &Option<Rc<dyn Checker>>,
    prefix: &str,
    suffix: &str,
    route: F,
) where
    F: Fn() -> Route,
{
    for path in [
        format!("{prefix}/{suffix}"),
        format!("{prefix}/v1/{suffix}"),
    ] {
        push_gateway_router(routers, checker, path, route());
    }
}

/// Register one gateway router with the shared request-log middleware.
fn push_gateway_router(
    routers: &mut Vec<Router>,
    checker: &Option<Rc<dyn Checker>>,
    path: String,
    route: Route,
) {
    routers.push(Router {
        path,
        route: route.wrap(from_fn(gateway::log_request)),
        checker: checker.clone(),
    });
}

/// Register authenticated request-logging fallbacks for unmatched paths
/// under `prefix`, so their 404s are recorded with a virtual key.
fn push_gateway_fallback(
    routers: &mut Vec<Router>,
    checker: &Option<Rc<dyn Checker>>,
    prefix: &str,
) {
    for path in [prefix.to_owned(), format!("{prefix}/{{tail:.*}}")] {
        push_gateway_router(
            routers,
            checker,
            path,
            web::to(gateway::api::gateway_not_found),
        );
    }
}

#[cfg(test)]
mod tests {
    use actix_cloud::tokio;
    use sea_orm::sea_query::{Alias, ExprTrait, PostgresQueryBuilder, Query, SimpleExpr};

    use super::{
        ilike_id, ilike_query, ilike_term, json_key_term_expr, new_gateway_api, parse_query,
        validate_model_schema,
    };
    use crate::core::entity::{ModelSchema, ModelSchemas, upstream_llms, virtual_keys};

    /// Expression matching `virtual_keys.name` for `value`.
    fn name_expr(value: &str) -> Option<SimpleExpr> {
        ilike_query(value, |term| ilike_term(&virtual_keys::Column::Name, term))
    }

    /// Render `SELECT "name" FROM "t" WHERE <expr>` with PostgreSQL.
    fn render(expr: SimpleExpr) -> String {
        Query::select()
            .column(Alias::new("name"))
            .from(Alias::new("t"))
            .and_where(expr)
            .to_owned()
            .to_string(PostgresQueryBuilder)
    }

    #[test]
    fn ilike_expr_renders_valid_postgres() {
        let value = "a%b_c\\d".to_owned();
        let sql = render(name_expr(&value).unwrap());
        assert!(sql.contains(r#""name" ILIKE"#), "{sql}");
        assert!(!sql.contains("ESCAPE"), "{sql}");
    }

    #[test]
    fn id_ilike_expr_casts_uuid_to_text() {
        let sql = render(ilike_id(&virtual_keys::Column::Id, "abc"));
        assert!(sql.contains("CAST"), "{sql}");
        assert!(sql.contains("text"), "{sql}");
        assert!(sql.contains("ILIKE"), "{sql}");
    }

    #[test]
    fn ilike_expr_ors_whitespace_separated_terms() {
        let value = "abc def".to_owned();
        let sql = render(name_expr(&value).unwrap());
        assert_eq!(sql.matches("ILIKE").count(), 2, "{sql}");
        assert!(sql.contains(" OR "), "{sql}");
    }

    #[test]
    fn ilike_expr_ands_plus_separated_terms() {
        let value = "abc+def".to_owned();
        let sql = render(name_expr(&value).unwrap());
        assert_eq!(sql.matches("ILIKE").count(), 2, "{sql}");
        assert!(sql.contains(" AND "), "{sql}");
        assert!(!sql.contains(" OR "), "{sql}");
    }

    #[test]
    fn ilike_expr_combines_and_and_or_terms() {
        let value = "abc+def ghi".to_owned();
        let sql = render(name_expr(&value).unwrap());
        assert_eq!(sql.matches("ILIKE").count(), 3, "{sql}");
        assert!(sql.contains(" AND "), "{sql}");
        assert!(sql.contains(" OR "), "{sql}");
    }

    #[test]
    fn ilike_expr_treats_space_wrapped_plus_as_and() {
        let value = "  abc + def  ".to_owned();
        let sql = render(name_expr(&value).unwrap());
        assert_eq!(sql.matches("ILIKE").count(), 2, "{sql}");
        assert!(sql.contains(" AND "), "{sql}");
        assert!(!sql.contains(" OR "), "{sql}");
    }

    #[test]
    fn parse_query_groups_terms() {
        let cases: &[(&str, Option<Vec<Vec<&str>>>)] = &[
            ("abc def", Some(vec![vec!["abc"], vec!["def"]])),
            ("  abc   def  ", Some(vec![vec!["abc"], vec!["def"]])),
            (
                "abc\tdef\nghi",
                Some(vec![vec!["abc"], vec!["def"], vec!["ghi"]]),
            ),
            ("abc+def", Some(vec![vec!["abc", "def"]])),
            ("abc + def", Some(vec![vec!["abc", "def"]])),
            ("abc+ def", Some(vec![vec!["abc", "def"]])),
            ("abc +def", Some(vec![vec!["abc", "def"]])),
            ("abc + + def", Some(vec![vec!["abc", "def"]])),
            ("abc+++def", Some(vec![vec!["abc", "def"]])),
            ("+abc+", Some(vec![vec!["abc"]])),
            (" + abc + def + ", Some(vec![vec!["abc", "def"]])),
            (
                "abc+def ghi+jkl",
                Some(vec![vec!["abc", "def"], vec!["ghi", "jkl"]]),
            ),
            ("abc + def ghi", Some(vec![vec!["abc", "def"], vec!["ghi"]])),
            ("", None),
            ("   ", None),
            ("+++", None),
            (" + \t + ", None),
        ];
        for (input, expected) in cases {
            assert_eq!(
                parse_query(input).as_deref(),
                expected.as_deref(),
                "parsing {input:?}"
            );
        }
    }

    #[test]
    fn ilike_expr_is_none_for_blank_query() {
        let value = " \t\n ".to_owned();
        assert!(name_expr(&value).is_none());
        assert!(
            ilike_query(&value, |term| json_key_term_expr(
                &upstream_llms::Column::ModelSchema,
                term
            ))
            .is_none()
        );
    }

    #[test]
    fn json_key_ilike_expr_ors_whitespace_separated_terms() {
        let value = "abc def".to_owned();
        let sql = render(
            ilike_query(&value, |term| {
                json_key_term_expr(&upstream_llms::Column::ModelSchema, term)
            })
            .unwrap(),
        );
        assert_eq!(sql.matches("jsonb_object_keys").count(), 2, "{sql}");
        assert!(sql.contains(" OR "), "{sql}");
    }

    #[test]
    fn json_key_ilike_expr_ands_plus_separated_terms() {
        let value = "abc+def".to_owned();
        let sql = render(
            ilike_query(&value, |term| {
                json_key_term_expr(&upstream_llms::Column::ModelSchema, term)
            })
            .unwrap(),
        );
        assert_eq!(sql.matches("jsonb_object_keys").count(), 2, "{sql}");
        assert!(sql.contains(" AND "), "{sql}");
    }

    #[test]
    fn json_key_ilike_expr_renders_valid_postgres() {
        let value = "a%b_c\\d".to_owned();
        let sql = render(
            ilike_query(&value, |term| {
                ilike_term(&upstream_llms::Column::Name, term).or(json_key_term_expr(
                    &upstream_llms::Column::ModelSchema,
                    term,
                ))
            })
            .unwrap(),
        );
        assert!(sql.contains(r#""name" ILIKE"#), "{sql}");
        assert!(sql.contains("jsonb_object_keys"), "{sql}");
        assert!(sql.contains(" OR "), "{sql}");
        assert!(!sql.contains("ESCAPE"), "{sql}");
    }

    #[test]
    fn upstream_query_matches_each_term_across_name_and_models() {
        let value = "abc+def".to_owned();
        let sql = render(
            ilike_query(&value, |term| {
                ilike_term(&upstream_llms::Column::Name, term).or(json_key_term_expr(
                    &upstream_llms::Column::ModelSchema,
                    term,
                ))
            })
            .unwrap(),
        );
        assert_eq!(sql.matches("ILIKE").count(), 4, "{sql}");
        assert_eq!(sql.matches("jsonb_object_keys").count(), 2, "{sql}");
        assert!(sql.contains(" AND "), "{sql}");
        assert!(sql.contains(" OR "), "{sql}");
    }

    #[test]
    fn model_schema_keys_must_match_ids() {
        fn schemas(key: &str, id: &str) -> ModelSchemas {
            let mut map = std::collections::BTreeMap::new();
            map.insert(
                key.to_owned(),
                ModelSchema {
                    id: id.to_owned(),
                    extra: Default::default(),
                },
            );
            ModelSchemas(map)
        }

        assert!(validate_model_schema(&schemas("m", "m")).is_ok());
        let err = validate_model_schema(&schemas("m", "other")).unwrap_err();
        assert_eq!(err.code, "model_schema_id_mismatch");
    }

    #[test]
    fn gateway_registers_authenticated_fallbacks_after_known_routes() {
        let routers = new_gateway_api();
        let position = |path: &str| {
            routers
                .iter()
                .position(|router| router.path == path)
                .unwrap_or_else(|| panic!("missing route {path}"))
        };
        for path in [
            "/anthropic/messages/count_tokens",
            "/anthropic/v1/messages/count_tokens",
        ] {
            assert!(
                routers[position(path)].checker.is_some(),
                "{path} is unauthenticated"
            );
        }
        let last_known = position("/openai/v1/responses");
        for path in ["/mcp/{name}", "/mcp/{name}/"] {
            let index = position(path);
            assert!(index > last_known, "{path} is registered too early");
            assert!(
                routers[index].checker.is_some(),
                "{path} is unauthenticated"
            );
        }
        for path in [
            "/openai",
            "/openai/{tail:.*}",
            "/anthropic",
            "/anthropic/{tail:.*}",
        ] {
            let index = position(path);
            assert!(index > last_known, "{path} is registered too early");
            assert!(
                routers[index].checker.is_some(),
                "{path} is unauthenticated"
            );
        }
    }

    #[actix_cloud::tokio::test]
    async fn gateway_fallback_returns_404() {
        use actix_cloud::actix_web::http::StatusCode;

        let response = super::gateway::api::gateway_not_found().await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }
}
