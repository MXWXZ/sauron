use actix_cloud::{
    actix_web::web::Data,
    response::{JsonResponse, RspResult},
    state::GlobalState,
    tracing::info,
};
use actix_web_validator::Json;

use crate::{
    SauronResponse,
    api::Sauron,
    core::auth::{
        SigninReqData,
        service::{AuthService, AuthServiceError},
    },
    finish_data, finish_err,
};

pub async fn signin(
    data: Json<SigninReqData>,
    sauron: Data<Sauron>,
    global: Data<GlobalState>,
) -> RspResult<JsonResponse> {
    let auth = AuthService::new(&sauron.db.conn, global.memorydb.clone());
    let data = data.into_inner();
    let resp = match auth.signin(&data).await {
        Ok(resp) => resp,
        Err(AuthServiceError::WrongCredentials) => finish_err!(SauronResponse::AuthInvalid),
        Err(e) => return Err(e.into()),
    };
    info!(user = data.username, "Admin signin");
    finish_data!(resp);
}
