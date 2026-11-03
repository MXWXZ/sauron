use actix_cloud::{
    actix_web::{
        HttpResponse,
        web::{Data, ReqData},
    },
    response::RspResult,
    state::GlobalState,
};

use crate::{
    api::{Request, Sauron},
    core::{
        gateway::models::{ModelList, collect_models},
        route_cache::service::RouteCacheService,
    },
};

/// Handler of `GET /openai/models` and `GET /anthropic/models`.
///
/// Returns the deduplicated model schemas of the enabled router policies
/// authorized to the calling virtual key, in policy priority order.
pub(crate) async fn list_models(
    req: ReqData<Request>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<HttpResponse> {
    let vkid = req.token.vkid.unwrap();
    let policies = RouteCacheService::new(&sauron.db.conn, global.memorydb.clone(), &sauron.cel)
        .snapshot(vkid)
        .await?
        .unwrap_or_default();
    let models = collect_models(policies);
    Ok(HttpResponse::Ok().json(ModelList {
        object: "list",
        data: models,
    }))
}
