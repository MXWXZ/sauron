use actix_cloud::{actix_web::web, router::Router};
use actix_cloud_extra::utils::StringUtil as _;
use sea_orm::{
    ColumnTrait,
    sea_query::{LikeExpr, SimpleExpr, extension::postgres::PgExpr},
};

use crate::api::{new_admin_checker, new_guest_checker, new_user_checker};

/// Helpers to turn strings into case-insensitive SeaORM/SeaQuery expressions.
pub trait IlikeExpr {
    /// Build `col ILIKE '%<self>%'`, escaping `\`, `%` and `_` in `self`.
    fn ilike_expr<T>(&self, col: T) -> SimpleExpr
    where
        T: ColumnTrait;
}

impl IlikeExpr for &String {
    fn ilike_expr<T>(&self, col: T) -> SimpleExpr
    where
        T: ColumnTrait,
    {
        sea_orm::prelude::Expr::col((col.entity_name(), col))
            .ilike(LikeExpr::new(format!("%{}%", self.like_escape())).escape('\\'))
    }
}

pub mod auth;
pub mod cel;
pub mod entity;
pub mod gateway;
pub mod request_log;
pub mod route_cache;
pub mod router_policy;
pub mod setting;
pub mod upstream_llm;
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
            path: "/request-logs".into(),
            route: web::delete().to(request_log::api::delete_request_logs),
            checker: admin.clone(),
        },
        Router {
            path: "/request-logs/{id}".into(),
            route: web::get().to(request_log::api::get_request_log),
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
            path: "/upstream-llms/{id}/test".into(),
            route: web::post().to(upstream_llm::api::test_upstream_llm),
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

/// Gateway routes mounted at the application root, authenticated by virtual
/// keys.
pub fn new_gateway_api() -> Vec<Router> {
    let user = new_user_checker();
    vec![
        Router {
            path: "/openai/models".into(),
            route: web::get().to(gateway::api::list_models),
            checker: user.clone(),
        },
        Router {
            path: "/anthropic/models".into(),
            route: web::get().to(gateway::api::list_models),
            checker: user,
        },
    ]
}
