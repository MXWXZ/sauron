use actix_cloud::chrono;
use actix_cloud_extra::{
    HyUuid,
    macros::{entity_behavior, entity_id, entity_timestamp},
};
use sea_orm::entity::prelude::*;
use serde::{Deserialize, Serialize};

use super::ModelSchemas;

/// Protocol conversion policy of a router policy.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, EnumIter, DeriveActiveEnum, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
#[sea_orm(rs_type = "String", db_type = "String(StringLen::N(16))")]
pub enum ConversionMode {
    /// Native endpoints first, then endpoints reachable through conversion.
    #[default]
    #[sea_orm(string_value = "native_first")]
    NativeFirst,
    /// Only upstreams that natively serve the requested endpoint.
    #[sea_orm(string_value = "never")]
    Never,
    /// Keep the policy target order and convert unsupported endpoints.
    #[sea_orm(string_value = "always")]
    Always,
}

impl ConversionMode {
    /// Stable wire id stored in the database and exposed by the API.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NativeFirst => "native_first",
            Self::Never => "never",
            Self::Always => "always",
        }
    }
}

#[sea_orm::model]
#[derive(Clone, Debug, PartialEq, Default, DeriveEntityModel, Serialize, Deserialize)]
#[sea_orm(table_name = "router_policies")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: HyUuid,
    pub name: String,
    /// Unique evaluation priority.
    pub priority: i32,
    /// Model schemas supported by the policy, keyed by model id.
    #[sea_orm(column_type = "JsonBinary")]
    pub model_schema: ModelSchemas,
    /// CEL condition expression.
    pub condition: String,
    /// CEL policy expression.
    pub policy: String,
    /// How upstream endpoints are selected and converted.
    #[serde(default)]
    pub conversion: ConversionMode,
    pub enable: bool,
    /// Error of the most recent evaluation, `None` when it succeeded.
    pub last_error: Option<String>,
    pub created_at: DateTimeUtc,
    pub updated_at: DateTimeUtc,
}

#[entity_id(HyUuid::new())]
#[entity_timestamp]
impl ActiveModel {}

#[entity_behavior]
impl ActiveModelBehavior for ActiveModel {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversion_mode_wire_ids_match_serde() {
        for (mode, id) in [
            (ConversionMode::NativeFirst, "native_first"),
            (ConversionMode::Never, "never"),
            (ConversionMode::Always, "always"),
        ] {
            assert_eq!(serde_json::to_value(mode).unwrap(), serde_json::json!(id));
            assert_eq!(
                serde_json::from_value::<ConversionMode>(serde_json::json!(id)).unwrap(),
                mode
            );
            assert_eq!(mode.as_str(), id);
        }
    }

    #[test]
    fn legacy_policy_rows_default_to_native_first() {
        let policy = Model {
            name: "policy".to_owned(),
            ..Default::default()
        };
        let mut value = serde_json::to_value(&policy).unwrap();
        value.as_object_mut().unwrap().remove("conversion");
        let decoded: Model = serde_json::from_value(value).unwrap();
        assert_eq!(decoded.conversion, ConversionMode::NativeFirst);
    }
}
