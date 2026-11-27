use actix_cloud::expect_fatal;
use serde::Deserialize;
use validator::Validate;

#[derive(Deserialize, Debug, Validate)]
#[serde(default)]
pub struct ConfigListen {
    #[validate(length(min = 1))]
    pub address: String,
    pub worker: usize,
    pub ssl: bool,
    #[validate(length(min = 1))]
    pub ssl_cert: Option<String>,
    #[validate(length(min = 1))]
    pub ssl_key: Option<String>,
}

impl Default for ConfigListen {
    fn default() -> Self {
        Self {
            address: "127.0.0.1:8080".into(),
            worker: 0,
            ssl: false,
            ssl_cert: None,
            ssl_key: None,
        }
    }
}

#[derive(Deserialize, Debug, Validate)]
pub struct ConfigDatabase {
    #[validate(length(min = 1))]
    pub dsn: String,
}

#[derive(Deserialize, Debug, Validate)]
#[serde(default)]
pub struct ConfigProxy {
    pub enable: bool,
    #[validate(length(min = 1))]
    pub ip_header: String,
    #[validate(length(min = 1))]
    pub port_header: Option<String>,
}

impl Default for ConfigProxy {
    fn default() -> Self {
        Self {
            enable: false,
            ip_header: "X-Real-IP".into(),
            port_header: None,
        }
    }
}

#[derive(Deserialize, Debug, Default, Validate)]
#[serde(default)]
pub struct ConfigHeader {
    #[validate(length(min = 1))]
    pub csp: Option<String>,
}

#[derive(Deserialize, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum CacheType {
    Memory,
    Redis,
}

#[derive(Deserialize, Debug, Validate)]
#[serde(default)]
pub struct ConfigCache {
    pub r#type: CacheType,
    #[validate(length(min = 1))]
    pub dsn: Option<String>,
    #[validate(range(min = 1024))]
    pub max_size: u64,
}

impl Default for ConfigCache {
    fn default() -> Self {
        Self {
            r#type: CacheType::Memory,
            dsn: None,
            max_size: 134_217_728,
        }
    }
}

#[derive(Deserialize, Debug, Validate)]
pub struct Config {
    #[validate(nested)]
    pub database: ConfigDatabase,
    #[serde(default)]
    #[validate(nested)]
    pub cache: ConfigCache,
    #[serde(default)]
    #[validate(nested)]
    pub listen: ConfigListen,
    #[serde(default)]
    #[validate(nested)]
    pub proxy: ConfigProxy,
    #[serde(default)]
    #[validate(nested)]
    pub header: ConfigHeader,
    #[serde(default = "default_lang")]
    #[validate(length(min = 1))]
    pub lang: String,
}

fn default_lang() -> String {
    "en-US".to_owned()
}

pub fn load_file<S: AsRef<str>>(path: S) -> (Config, actix_cloud::config::Config) {
    let cfg = expect_fatal!(
        actix_cloud::config::Config::builder()
            .add_source(actix_cloud::config::File::with_name(path.as_ref()))
            .build(),
        format!("config file `{}` load failed", path.as_ref())
    );
    parse(cfg)
}

fn parse(cfg: actix_cloud::config::Config) -> (Config, actix_cloud::config::Config) {
    let ret: Config = expect_fatal!(cfg.clone().try_deserialize(), "config file invalid");
    if let Err(e) = ret.validate() {
        panic!("{e}");
    }
    // additional checker
    if ret.listen.ssl {
        assert!(
            ret.listen.ssl_key.is_some(),
            "`listen.ssl_key` is not provided"
        );
        assert!(
            ret.listen.ssl_cert.is_some(),
            "`listen.ssl_cert` is not provided"
        );
    }
    if ret.cache.r#type == CacheType::Redis {
        assert!(ret.cache.dsn.is_some(), "`cache.dsn` is not provided");
    }

    (ret, cfg)
}
