use actix_cloud::{
    actix_web::{
        App, HttpResponse, HttpServer,
        dev::{ResourceDef, ServiceRequest, ServiceResponse, fn_service},
        guard,
        middleware::{self, from_fn},
        web::{Data, PayloadConfig, resource, scope},
    },
    build_router,
    logger::Logger,
    request,
    security::SecurityHeader,
    tracing::{info, warn},
    tracing_actix_web::TracingLogger,
    unwrap_fatal, utils,
};
use actix_files::NamedFile;
use actix_web_validator::QsQueryConfig;
use serde_qs::Config as QsConfig;

use crate::{
    Cli,
    api::{
        Sauron, TRACE_HEADER, TracingMiddleware, error_middleware, get_lang, get_real_ip, new_api,
    },
    cmd::init,
    core::{
        cel::CelEngine,
        gateway::Scheduler,
        new_gateway_api,
        setting::{CACHE_MAX_CEL_ITEMS, service::SettingService},
    },
};

/// Maximum accepted request body size, in bytes (128 MiB).
const MAX_PAYLOAD_SIZE: usize = 128 * 1024 * 1024;

pub async fn command(cli: &Cli, logger: Option<Logger>) {
    let init_info = init(cli, logger).await;
    if !init_info.config.listen.ssl && !init_info.config.proxy.enable {
        warn!("SSL is not enabled, your traffic is at risk")
    }
    let setting = SettingService::new(&init_info.db.conn);
    unwrap_fatal!(setting.init_setting().await);
    let max_cel_items = unwrap_fatal!(setting.get(&CACHE_MAX_CEL_ITEMS).await);

    // 0 means auto detect
    let mut worker = init_info.config.listen.worker;
    if worker == 0 {
        worker = num_cpus::get_physical();
    }
    let mut front_header = SecurityHeader::default();
    if init_info.config.listen.ssl {
        front_header.set_default_hsts();
    }
    // Backend responses (`/api` and the gateway) always keep the built-in
    // strict CSP, so capture their header before applying the frontend
    // override; the inner scope's `DefaultHeaders` takes precedence over the
    // outer one.
    let back_header = front_header.clone();
    if let Some(csp) = &init_info.config.header.csp {
        front_header.content_security_policy = csp.clone();
    }

    // run server
    let state = init_info.state.build();
    let scheduler = Scheduler::new(state.memorydb.clone());
    scheduler.start();
    let sauron = Data::new(Sauron {
        db: init_info.db,
        config: init_info.config,
        cel: CelEngine::new(max_cel_items),
        scheduler,
    });
    crate::core::statistics::sampler::start(sauron.clone());

    let server = HttpServer::new({
        let state = state.clone();
        let sauron = sauron.clone();
        move || {
            let gateway = new_gateway_api();
            // The gateway shares the backend security header, but a root scope
            // would also match every SPA path and shadow the static files, so
            // only claim requests that one of the gateway routes can match.
            let gateway_paths = gateway
                .iter()
                .map(|i| ResourceDef::new(i.path.as_str()))
                .collect::<Vec<_>>();
            let gateway_guard = guard::fn_guard(move |ctx| {
                gateway_paths
                    .iter()
                    .any(|path| path.is_match(ctx.head().uri.path()))
            });
            App::new()
                .service(
                    scope("")
                        .configure(build_router(gateway))
                        .guard(gateway_guard)
                        .wrap(back_header.clone().build()),
                )
                .service(
                    scope("/api")
                        .configure(build_router(new_api()))
                        .wrap(back_header.clone().build()),
                )
                // Browsers probe `/.well-known` paths automatically (e.g. Chrome
                // DevTools requests `com.chrome.devtools.json`). Answer them with
                // a plain 404 here; otherwise `actix_files` rejects the leading
                // dot segment with a 400 that `error_middleware` logs as an error.
                .service(
                    resource("/.well-known/{tail:.*}")
                        .to(|| async { HttpResponse::NotFound().finish() }),
                )
                .service(
                    resource("/.well-known").to(|| async { HttpResponse::NotFound().finish() }),
                )
                .service(
                    actix_files::Files::new("/", "./assets")
                        .index_file("index.html")
                        .default_handler(fn_service(|req: ServiceRequest| async {
                            let (req, _) = req.into_parts();
                            let file = NamedFile::open("./assets/index.html")?;
                            let res = file.into_response(&req);
                            Ok(ServiceResponse::new(req, res))
                        })),
                )
                .wrap(front_header.clone().build())
                .wrap(
                    request::Middleware::new()
                        .trace_header(TRACE_HEADER)
                        .lang(get_lang)
                        .real_ip(get_real_ip),
                )
                .wrap(from_fn(error_middleware))
                .wrap(TracingLogger::<TracingMiddleware>::new())
                .wrap(middleware::Compress::default())
                .app_data(PayloadConfig::new(MAX_PAYLOAD_SIZE))
                // Browsers and HTTP clients percent-encode `[]` in repeated
                // query keys (`enable%5B%5D=true`); non-strict parsing accepts
                // both encoded and raw brackets.
                .app_data(QsQueryConfig::default().qs_config(QsConfig::new(5, false)))
                .app_data(state.clone())
                .app_data(sauron.clone())
        }
    })
    .workers(worker);

    let address = &sauron.config.listen.address;
    // Bind with rustls when SSL is enabled, plain tcp otherwise.
    let server = if sauron.config.listen.ssl {
        server
            .bind_rustls_0_23(
                address,
                utils::load_rustls_config(
                    sauron.config.listen.ssl_cert.clone().unwrap(),
                    sauron.config.listen.ssl_key.clone().unwrap(),
                )
                .unwrap(),
            )
            .unwrap()
            .run()
    } else {
        unwrap_fatal!(server.bind(address)).run()
    };
    info!("listening on {address}");
    unwrap_fatal!(state.server.start(server).await);
}
