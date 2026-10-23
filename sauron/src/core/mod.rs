use actix_cloud::{actix_web::web, router::Router};

use crate::api::{new_admin_checker, new_guest_checker};

pub mod auth;
pub mod entity;
pub mod setting;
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
