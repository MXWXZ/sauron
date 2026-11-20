use actix_cloud::{
    actix_web::{
        HttpResponse,
        http::header,
        web::{Bytes, Data, ReqData},
    },
    response::RspResult,
    state::GlobalState,
};
use serde::Deserialize;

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

/// Fields of an Anthropic Messages request needed by the placeholder handler.
#[derive(Deserialize)]
struct MessagesRequest {
    #[serde(default)]
    stream: bool,
}

/// Handler of `POST /anthropic/v1/messages`.
///
/// Framework placeholder: prints the raw request body and echoes it back
/// through [`respond`].
pub(crate) async fn anthropic_messages(body: Bytes) -> HttpResponse {
    println!("{}", String::from_utf8_lossy(&body));
    let stream =
        serde_json::from_slice::<MessagesRequest>(&body).is_ok_and(|request| request.stream);
    respond(body, stream)
}

/// Build the echo response shared by streaming and non-streaming requests.
///
/// Only the content type and cache header differ.
fn respond(body: Bytes, stream: bool) -> HttpResponse {
    let mut response = HttpResponse::Ok();
    if stream {
        response
            .content_type("text/event-stream")
            .insert_header((header::CACHE_CONTROL, "no-cache"));
    } else {
        response.content_type("application/json");
    }
    response.body(body)
}
