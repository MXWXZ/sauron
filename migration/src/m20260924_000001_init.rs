use sea_orm_migration::{prelude::*, schema::*, sea_query::extension::postgres::Type};

#[derive(DeriveIden)]
enum RequestLogStatus {
    #[sea_orm(iden = "request_log_status")]
    Type,
    #[sea_orm(iden = "created")]
    Created,
    #[sea_orm(iden = "queued")]
    Queued,
    #[sea_orm(iden = "awaked")]
    Awaked,
    #[sea_orm(iden = "sent")]
    Sent,
    #[sea_orm(iden = "outputting")]
    Outputting,
    #[sea_orm(iden = "completed")]
    Completed,
}

const REQUEST_LOG_STATUSES: [RequestLogStatus; 6] = [
    RequestLogStatus::Created,
    RequestLogStatus::Queued,
    RequestLogStatus::Awaked,
    RequestLogStatus::Sent,
    RequestLogStatus::Outputting,
    RequestLogStatus::Completed,
];

#[derive(DeriveIden)]
enum Settings {
    Table,
    ID,
    Name,
    Value,
    CreatedAt,
    UpdatedAt,
}

#[derive(DeriveIden)]
enum VirtualKeys {
    Table,
    ID,
    Name,
    Key,
    Priority,
    Quota,
    Enable,
    CreatedAt,
    UpdatedAt,
}

#[derive(DeriveIden)]
enum UpstreamLlms {
    Table,
    ID,
    Name,
    Endpoints,
    OpenAiBase,
    AnthropicBase,
    ApiKey,
    IdleTimeout,
    Timeout,
    MaxConcurrency,
    Pricing,
    Quota,
    MaxRetry,
    MaxCooldown,
    Enable,
    LastError,
    ModelSchema,
    CreatedAt,
    UpdatedAt,
}

#[derive(DeriveIden)]
enum UpstreamMcps {
    Table,
    ID,
    Name,
    Url,
    Headers,
    Tools,
    IdleTimeout,
    Timeout,
    Enable,
    LastError,
    CreatedAt,
    UpdatedAt,
}

#[derive(DeriveIden)]
enum McpLogs {
    Table,
    ID,
    UpstreamMcpId,
    UpstreamMcpName,
    VirtualKeyId,
    VirtualKeyName,
    SessionId,
    ToolName,
    HttpCode,
    JsonrpcCode,
    ToolIsError,
    Error,
    DurationMs,
    ClientIp,
    UserAgent,
    CreatedAt,
    UpdatedAt,
}

#[derive(DeriveIden)]
enum RouterPolicies {
    Table,
    ID,
    Name,
    Priority,
    ModelSchema,
    Condition,
    Policy,
    Conversion,
    Enable,
    LastError,
    CreatedAt,
    UpdatedAt,
}

#[derive(DeriveIden)]
enum VirtualKeyRouterPolicies {
    Table,
    ID,
    VirtualKeyId,
    RouterPolicyId,
    CreatedAt,
    UpdatedAt,
}

#[derive(DeriveIden)]
enum VirtualKeyMcpTools {
    Table,
    ID,
    VirtualKeyId,
    UpstreamMcpId,
    ToolName,
    CreatedAt,
    UpdatedAt,
}

#[derive(DeriveIden)]
enum RequestLogs {
    Table,
    ID,
    ParentId,
    VirtualKeyId,
    VirtualKeyName,
    SessionId,
    Method,
    Path,
    Model,
    UpstreamModel,
    RequestEndpoint,
    UpstreamEndpoint,
    RouterPolicyId,
    RouterPolicyName,
    UpstreamLlmId,
    UpstreamLlmName,
    Status,
    StatusCode,
    Error,
    Losses,
    StopReason,
    Stream,
    InputTokens,
    OutputTokens,
    CachedTokens,
    Cost,
    TotalTokens,
    ParseMs,
    QueueMs,
    SendMs,
    TtftMs,
    OutputMs,
    TotalMs,
    ClientIp,
    UserAgent,
    RequestParams,
    CreatedAt,
    UpdatedAt,
}

#[derive(DeriveIden)]
enum RequestLogBodies {
    Table,
    ID,
    RequestLogId,
    RequestBody,
    ResponseBody,
    CreatedAt,
    UpdatedAt,
}

#[derive(DeriveIden)]
enum UsageCounters {
    Table,
    ID,
    Scope,
    ScopeId,
    Period,
    PeriodStart,
    Amount,
    CreatedAt,
    UpdatedAt,
}

#[derive(DeriveIden)]
enum SchedulerSamples {
    Table,
    ID,
    UpstreamLlmId,
    InFlight,
    Queued,
    Concurrency,
    CreatedAt,
}

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let mut status_type = Type::create();
        status_type
            .as_enum(RequestLogStatus::Type)
            .values(REQUEST_LOG_STATUSES);
        manager.create_type(status_type).await?;
        manager
            .create_table(
                Table::create()
                    .table(Settings::Table)
                    .if_not_exists()
                    .col(pk_uuid(Settings::ID))
                    .col(string_len_uniq(Settings::Name, 256))
                    .col(string(Settings::Value))
                    .col(timestamp_with_time_zone(Settings::CreatedAt))
                    .col(timestamp_with_time_zone(Settings::UpdatedAt))
                    .to_owned(),
            )
            .await?;
        manager
            .create_table(
                Table::create()
                    .table(VirtualKeys::Table)
                    .if_not_exists()
                    .col(pk_uuid(VirtualKeys::ID))
                    .col(string_len_uniq(VirtualKeys::Name, 256))
                    .col(string_uniq(VirtualKeys::Key))
                    .col(integer(VirtualKeys::Priority))
                    .col(json_binary(VirtualKeys::Quota).default(Expr::cust("'{}'::jsonb")))
                    .col(boolean(VirtualKeys::Enable).default(false))
                    .col(timestamp_with_time_zone(VirtualKeys::CreatedAt))
                    .col(timestamp_with_time_zone(VirtualKeys::UpdatedAt))
                    .check(Check::named(
                        "ck_virtual_keys_quota_object",
                        Expr::cust("jsonb_typeof(quota) = 'object'"),
                    ))
                    .to_owned(),
            )
            .await?;
        manager
            .create_table(
                Table::create()
                    .table(UpstreamLlms::Table)
                    .if_not_exists()
                    .col(pk_uuid(UpstreamLlms::ID))
                    .col(string_len_uniq(UpstreamLlms::Name, 256))
                    .col(json_binary(UpstreamLlms::Endpoints).default(Expr::cust("'[]'::jsonb")))
                    .col(string_len(UpstreamLlms::OpenAiBase, 2048))
                    .col(string_len(UpstreamLlms::AnthropicBase, 2048))
                    .col(string(UpstreamLlms::ApiKey))
                    .col(integer(UpstreamLlms::IdleTimeout))
                    .col(integer(UpstreamLlms::Timeout))
                    .col(integer(UpstreamLlms::MaxConcurrency).default(0))
                    .col(json_binary(UpstreamLlms::Pricing).default(Expr::cust("'{}'::jsonb")))
                    .col(json_binary(UpstreamLlms::Quota).default(Expr::cust("'{}'::jsonb")))
                    .col(integer(UpstreamLlms::MaxRetry))
                    .col(integer(UpstreamLlms::MaxCooldown))
                    .col(boolean(UpstreamLlms::Enable).default(true))
                    .col(string_null(UpstreamLlms::LastError).default("Unknown"))
                    .col(json_binary(UpstreamLlms::ModelSchema))
                    .col(timestamp_with_time_zone(UpstreamLlms::CreatedAt))
                    .col(timestamp_with_time_zone(UpstreamLlms::UpdatedAt))
                    .check(Check::named(
                        "ck_upstream_llms_model_schema_object",
                        Expr::cust("jsonb_typeof(model_schema) = 'object'"),
                    ))
                    .check(Check::named(
                        "ck_upstream_llms_endpoints_array",
                        Expr::cust("jsonb_typeof(endpoints) = 'array'"),
                    ))
                    .check(Check::named(
                        "ck_upstream_llms_max_retry_nonnegative",
                        Expr::cust("max_retry >= 0"),
                    ))
                    .check(Check::named(
                        "ck_upstream_llms_max_cooldown_positive",
                        Expr::cust("max_cooldown >= 1"),
                    ))
                    .check(Check::named(
                        "ck_upstream_llms_max_concurrency_nonnegative",
                        Expr::cust("max_concurrency >= 0"),
                    ))
                    .check(Check::named(
                        "ck_upstream_llms_pricing_object",
                        Expr::cust("jsonb_typeof(pricing) = 'object'"),
                    ))
                    .check(Check::named(
                        "ck_upstream_llms_quota_object",
                        Expr::cust("jsonb_typeof(quota) = 'object'"),
                    ))
                    .to_owned(),
            )
            .await?;
        manager
            .create_table(
                Table::create()
                    .table(UpstreamMcps::Table)
                    .if_not_exists()
                    .col(pk_uuid(UpstreamMcps::ID))
                    .col(string_len_uniq(UpstreamMcps::Name, 256))
                    .col(string_len(UpstreamMcps::Url, 2048))
                    .col(json_binary(UpstreamMcps::Headers).default(Expr::cust("'{}'::jsonb")))
                    .col(json_binary(UpstreamMcps::Tools).default(Expr::cust("'{}'::jsonb")))
                    .col(integer(UpstreamMcps::IdleTimeout))
                    .col(integer(UpstreamMcps::Timeout))
                    .col(boolean(UpstreamMcps::Enable).default(true))
                    .col(string_null(UpstreamMcps::LastError).default("Unknown"))
                    .col(timestamp_with_time_zone(UpstreamMcps::CreatedAt))
                    .col(timestamp_with_time_zone(UpstreamMcps::UpdatedAt))
                    .check(Check::named(
                        "ck_upstream_mcps_headers_object",
                        Expr::cust("jsonb_typeof(headers) = 'object'"),
                    ))
                    .check(Check::named(
                        "ck_upstream_mcps_tools_object",
                        Expr::cust("jsonb_typeof(tools) = 'object'"),
                    ))
                    .to_owned(),
            )
            .await?;
        manager
            .create_table(
                Table::create()
                    .table(McpLogs::Table)
                    .if_not_exists()
                    .col(pk_uuid(McpLogs::ID))
                    .col(uuid(McpLogs::UpstreamMcpId))
                    .col(string_len(McpLogs::UpstreamMcpName, 256))
                    .col(uuid(McpLogs::VirtualKeyId))
                    .col(string_len(McpLogs::VirtualKeyName, 256))
                    .col(string_len_null(McpLogs::SessionId, 256))
                    .col(string_len(McpLogs::ToolName, 256))
                    .col(integer_null(McpLogs::HttpCode))
                    .col(integer_null(McpLogs::JsonrpcCode))
                    .col(boolean_null(McpLogs::ToolIsError))
                    .col(text_null(McpLogs::Error))
                    .col(integer_null(McpLogs::DurationMs))
                    .col(string_len_null(McpLogs::ClientIp, 64))
                    .col(string_len_null(McpLogs::UserAgent, 512))
                    .col(timestamp_with_time_zone(McpLogs::CreatedAt))
                    .col(timestamp_with_time_zone(McpLogs::UpdatedAt))
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("idx_mcp_logs_created_at")
                    .table(McpLogs::Table)
                    .col(McpLogs::CreatedAt)
                    .if_not_exists()
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("idx_mcp_logs_upstream_created_at")
                    .table(McpLogs::Table)
                    .col(McpLogs::UpstreamMcpId)
                    .col(McpLogs::CreatedAt)
                    .if_not_exists()
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("idx_mcp_logs_virtual_key_created_at")
                    .table(McpLogs::Table)
                    .col(McpLogs::VirtualKeyId)
                    .col(McpLogs::CreatedAt)
                    .if_not_exists()
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("idx_mcp_logs_tool_name")
                    .table(McpLogs::Table)
                    .col(McpLogs::ToolName)
                    .if_not_exists()
                    .to_owned(),
            )
            .await?;
        manager
            .create_table(
                Table::create()
                    .table(RouterPolicies::Table)
                    .if_not_exists()
                    .col(pk_uuid(RouterPolicies::ID))
                    .col(string_len_uniq(RouterPolicies::Name, 256))
                    .col(integer_uniq(RouterPolicies::Priority))
                    .col(json_binary(RouterPolicies::ModelSchema))
                    .col(string(RouterPolicies::Condition))
                    .col(string(RouterPolicies::Policy))
                    .col(string_len(RouterPolicies::Conversion, 16).default("native_first"))
                    .col(boolean(RouterPolicies::Enable).default(true))
                    .col(string_null(RouterPolicies::LastError).default("Unknown"))
                    .col(timestamp_with_time_zone(RouterPolicies::CreatedAt))
                    .col(timestamp_with_time_zone(RouterPolicies::UpdatedAt))
                    .check(Check::named(
                        "ck_router_policies_model_schema_object",
                        Expr::cust("jsonb_typeof(model_schema) = 'object'"),
                    ))
                    .check(Check::named(
                        "ck_router_policies_conversion",
                        Expr::cust("conversion IN ('never', 'native_first', 'always')"),
                    ))
                    .to_owned(),
            )
            .await?;
        manager
            .create_table(
                Table::create()
                    .table(VirtualKeyRouterPolicies::Table)
                    .if_not_exists()
                    .col(pk_uuid(VirtualKeyRouterPolicies::ID))
                    .col(uuid(VirtualKeyRouterPolicies::VirtualKeyId))
                    .col(uuid(VirtualKeyRouterPolicies::RouterPolicyId))
                    .col(timestamp_with_time_zone(
                        VirtualKeyRouterPolicies::CreatedAt,
                    ))
                    .col(timestamp_with_time_zone(
                        VirtualKeyRouterPolicies::UpdatedAt,
                    ))
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_virtual_key_router_policies_virtual_key")
                            .from(
                                VirtualKeyRouterPolicies::Table,
                                VirtualKeyRouterPolicies::VirtualKeyId,
                            )
                            .to(VirtualKeys::Table, VirtualKeys::ID)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_virtual_key_router_policies_router_policy")
                            .from(
                                VirtualKeyRouterPolicies::Table,
                                VirtualKeyRouterPolicies::RouterPolicyId,
                            )
                            .to(RouterPolicies::Table, RouterPolicies::ID)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("uk_virtual_key_router_policies_pair")
                    .table(VirtualKeyRouterPolicies::Table)
                    .col(VirtualKeyRouterPolicies::VirtualKeyId)
                    .col(VirtualKeyRouterPolicies::RouterPolicyId)
                    .unique()
                    .if_not_exists()
                    .to_owned(),
            )
            .await?;
        manager
            .create_table(
                Table::create()
                    .table(VirtualKeyMcpTools::Table)
                    .if_not_exists()
                    .col(pk_uuid(VirtualKeyMcpTools::ID))
                    .col(uuid(VirtualKeyMcpTools::VirtualKeyId))
                    .col(uuid(VirtualKeyMcpTools::UpstreamMcpId))
                    .col(string_len(VirtualKeyMcpTools::ToolName, 256))
                    .col(timestamp_with_time_zone(VirtualKeyMcpTools::CreatedAt))
                    .col(timestamp_with_time_zone(VirtualKeyMcpTools::UpdatedAt))
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_virtual_key_mcp_tools_virtual_key")
                            .from(VirtualKeyMcpTools::Table, VirtualKeyMcpTools::VirtualKeyId)
                            .to(VirtualKeys::Table, VirtualKeys::ID)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_virtual_key_mcp_tools_upstream_mcp")
                            .from(VirtualKeyMcpTools::Table, VirtualKeyMcpTools::UpstreamMcpId)
                            .to(UpstreamMcps::Table, UpstreamMcps::ID)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("uk_virtual_key_mcp_tools_pair")
                    .table(VirtualKeyMcpTools::Table)
                    .col(VirtualKeyMcpTools::VirtualKeyId)
                    .col(VirtualKeyMcpTools::UpstreamMcpId)
                    .col(VirtualKeyMcpTools::ToolName)
                    .unique()
                    .if_not_exists()
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("idx_virtual_key_mcp_tools_upstream")
                    .table(VirtualKeyMcpTools::Table)
                    .col(VirtualKeyMcpTools::UpstreamMcpId)
                    .if_not_exists()
                    .to_owned(),
            )
            .await?;
        manager
            .create_table(
                Table::create()
                    .table(RequestLogs::Table)
                    .if_not_exists()
                    .col(pk_uuid(RequestLogs::ID))
                    .col(uuid_null(RequestLogs::ParentId))
                    .col(uuid(RequestLogs::VirtualKeyId))
                    .col(string_len(RequestLogs::VirtualKeyName, 256))
                    .col(string_len_null(RequestLogs::SessionId, 256))
                    .col(string_len(RequestLogs::Method, 16))
                    .col(string_len(RequestLogs::Path, 2048))
                    .col(string_len_null(RequestLogs::Model, 256))
                    .col(string_len_null(RequestLogs::UpstreamModel, 256))
                    .col(string_len_null(RequestLogs::RequestEndpoint, 64))
                    .col(string_len_null(RequestLogs::UpstreamEndpoint, 64))
                    .col(uuid_null(RequestLogs::RouterPolicyId))
                    .col(string_len_null(RequestLogs::RouterPolicyName, 256))
                    .col(uuid_null(RequestLogs::UpstreamLlmId))
                    .col(string_len_null(RequestLogs::UpstreamLlmName, 256))
                    .col(
                        enumeration(
                            RequestLogs::Status,
                            RequestLogStatus::Type,
                            REQUEST_LOG_STATUSES,
                        )
                        .default("created"),
                    )
                    .col(integer_null(RequestLogs::StatusCode))
                    .col(text_null(RequestLogs::Error))
                    .col(json_binary_null(RequestLogs::Losses))
                    .col(string_len_null(RequestLogs::StopReason, 64))
                    .col(boolean(RequestLogs::Stream).default(false))
                    .col(integer_null(RequestLogs::InputTokens))
                    .col(integer_null(RequestLogs::OutputTokens))
                    .col(integer_null(RequestLogs::CachedTokens))
                    .col(decimal_len_null(RequestLogs::Cost, 20, 9))
                    .col(
                        integer_null(RequestLogs::TotalTokens).generated(
                            Expr::case(
                                Expr::col(RequestLogs::InputTokens)
                                    .is_null()
                                    .and(Expr::col(RequestLogs::OutputTokens).is_null())
                                    .and(Expr::col(RequestLogs::CachedTokens).is_null()),
                                Expr::cust("NULL"),
                            )
                            .finally(
                                Expr::col(RequestLogs::InputTokens)
                                    .if_null(0)
                                    .add(Expr::col(RequestLogs::OutputTokens).if_null(0))
                                    .add(Expr::col(RequestLogs::CachedTokens).if_null(0)),
                            ),
                            true,
                        ),
                    )
                    .col(integer_null(RequestLogs::ParseMs))
                    .col(integer_null(RequestLogs::QueueMs))
                    .col(integer_null(RequestLogs::SendMs))
                    .col(integer_null(RequestLogs::TtftMs))
                    .col(integer_null(RequestLogs::OutputMs))
                    .col(
                        integer_null(RequestLogs::TotalMs).generated(
                            Expr::case(
                                Expr::col(RequestLogs::ParseMs)
                                    .is_null()
                                    .and(Expr::col(RequestLogs::QueueMs).is_null())
                                    .and(Expr::col(RequestLogs::SendMs).is_null())
                                    .and(Expr::col(RequestLogs::TtftMs).is_null())
                                    .and(Expr::col(RequestLogs::OutputMs).is_null()),
                                Expr::cust("NULL"),
                            )
                            .finally(
                                Expr::col(RequestLogs::ParseMs)
                                    .if_null(0)
                                    .add(Expr::col(RequestLogs::QueueMs).if_null(0))
                                    .add(Expr::col(RequestLogs::SendMs).if_null(0))
                                    .add(Expr::col(RequestLogs::TtftMs).if_null(0))
                                    .add(Expr::col(RequestLogs::OutputMs).if_null(0)),
                            ),
                            true,
                        ),
                    )
                    .col(string_len_null(RequestLogs::ClientIp, 64))
                    .col(string_len_null(RequestLogs::UserAgent, 512))
                    .col(json_binary_null(RequestLogs::RequestParams))
                    .col(timestamp_with_time_zone(RequestLogs::CreatedAt))
                    .col(timestamp_with_time_zone(RequestLogs::UpdatedAt))
                    .check(Check::named(
                        "ck_request_logs_losses_array",
                        Expr::cust("losses IS NULL OR jsonb_typeof(losses) = 'array'"),
                    ))
                    .check(Check::named(
                        "ck_request_logs_cost_nonnegative",
                        Expr::cust("cost IS NULL OR cost >= 0"),
                    ))
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_request_logs_parent")
                            .from(RequestLogs::Table, RequestLogs::ParentId)
                            .to(RequestLogs::Table, RequestLogs::ID)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;
        manager
            .create_table(
                Table::create()
                    .table(RequestLogBodies::Table)
                    .if_not_exists()
                    .col(pk_uuid(RequestLogBodies::ID))
                    .col(uuid(RequestLogBodies::RequestLogId))
                    .col(text_null(RequestLogBodies::RequestBody))
                    .col(text_null(RequestLogBodies::ResponseBody))
                    .col(timestamp_with_time_zone(RequestLogBodies::CreatedAt))
                    .col(timestamp_with_time_zone(RequestLogBodies::UpdatedAt))
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_request_log_bodies_request_log")
                            .from(RequestLogBodies::Table, RequestLogBodies::RequestLogId)
                            .to(RequestLogs::Table, RequestLogs::ID)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("uk_request_log_bodies_request_log_id")
                    .table(RequestLogBodies::Table)
                    .col(RequestLogBodies::RequestLogId)
                    .unique()
                    .if_not_exists()
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("uk_request_logs_parent_id")
                    .table(RequestLogs::Table)
                    .col(RequestLogs::ParentId)
                    .unique()
                    .if_not_exists()
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("idx_request_logs_root_created_at")
                    .table(RequestLogs::Table)
                    .col(RequestLogs::CreatedAt)
                    .and_where(Expr::col(RequestLogs::ParentId).is_null())
                    .if_not_exists()
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("idx_request_logs_root_virtual_key_created_at")
                    .table(RequestLogs::Table)
                    .col(RequestLogs::VirtualKeyId)
                    .col(RequestLogs::CreatedAt)
                    .and_where(Expr::col(RequestLogs::ParentId).is_null())
                    .if_not_exists()
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("idx_request_logs_created_at")
                    .table(RequestLogs::Table)
                    .col(RequestLogs::CreatedAt)
                    .if_not_exists()
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("idx_request_logs_model")
                    .table(RequestLogs::Table)
                    .col(RequestLogs::Model)
                    .if_not_exists()
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("idx_request_logs_upstream_llm_id")
                    .table(RequestLogs::Table)
                    .col(RequestLogs::UpstreamLlmId)
                    .if_not_exists()
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("idx_request_logs_router_policy_id")
                    .table(RequestLogs::Table)
                    .col(RequestLogs::RouterPolicyId)
                    .if_not_exists()
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("idx_request_logs_status")
                    .table(RequestLogs::Table)
                    .col(RequestLogs::Status)
                    .if_not_exists()
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("idx_request_logs_upstream_llm_created_at")
                    .table(RequestLogs::Table)
                    .col(RequestLogs::UpstreamLlmId)
                    .col(RequestLogs::CreatedAt)
                    .if_not_exists()
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("idx_request_logs_virtual_key_created_at")
                    .table(RequestLogs::Table)
                    .col(RequestLogs::VirtualKeyId)
                    .col(RequestLogs::CreatedAt)
                    .if_not_exists()
                    .to_owned(),
            )
            .await?;
        manager
            .create_table(
                Table::create()
                    .table(UsageCounters::Table)
                    .if_not_exists()
                    .col(pk_uuid(UsageCounters::ID))
                    .col(string_len(UsageCounters::Scope, 16))
                    .col(uuid(UsageCounters::ScopeId))
                    .col(string_len(UsageCounters::Period, 8))
                    .col(timestamp_with_time_zone(UsageCounters::PeriodStart))
                    .col(decimal_len(UsageCounters::Amount, 20, 9).default(0))
                    .col(timestamp_with_time_zone(UsageCounters::CreatedAt))
                    .col(timestamp_with_time_zone(UsageCounters::UpdatedAt))
                    .check(Check::named(
                        "ck_usage_counters_scope",
                        Expr::cust("scope IN ('upstream', 'virtual_key')"),
                    ))
                    .check(Check::named(
                        "ck_usage_counters_period",
                        Expr::cust("period IN ('daily', 'monthly')"),
                    ))
                    .check(Check::named(
                        "ck_usage_counters_amount_nonnegative",
                        Expr::cust("amount >= 0"),
                    ))
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("uk_usage_counters_scope_period")
                    .table(UsageCounters::Table)
                    .col(UsageCounters::Scope)
                    .col(UsageCounters::ScopeId)
                    .col(UsageCounters::Period)
                    .col(UsageCounters::PeriodStart)
                    .unique()
                    .if_not_exists()
                    .to_owned(),
            )
            .await?;
        manager
            .create_table(
                Table::create()
                    .table(SchedulerSamples::Table)
                    .if_not_exists()
                    .col(pk_uuid(SchedulerSamples::ID))
                    .col(uuid(SchedulerSamples::UpstreamLlmId))
                    .col(integer(SchedulerSamples::InFlight))
                    .col(integer(SchedulerSamples::Queued))
                    .col(integer(SchedulerSamples::Concurrency))
                    .col(timestamp_with_time_zone(SchedulerSamples::CreatedAt))
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_scheduler_samples_upstream_llm")
                            .from(SchedulerSamples::Table, SchedulerSamples::UpstreamLlmId)
                            .to(UpstreamLlms::Table, UpstreamLlms::ID)
                            .on_delete(ForeignKeyAction::Cascade),
                    )
                    .check(Check::named(
                        "ck_scheduler_samples_in_flight_nonnegative",
                        Expr::cust("in_flight >= 0"),
                    ))
                    .check(Check::named(
                        "ck_scheduler_samples_queued_nonnegative",
                        Expr::cust("queued >= 0"),
                    ))
                    .check(Check::named(
                        "ck_scheduler_samples_concurrency_nonnegative",
                        Expr::cust("concurrency >= 0"),
                    ))
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("uk_scheduler_samples_upstream_time")
                    .table(SchedulerSamples::Table)
                    .col(SchedulerSamples::UpstreamLlmId)
                    .col(SchedulerSamples::CreatedAt)
                    .unique()
                    .if_not_exists()
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("idx_scheduler_samples_created_at")
                    .table(SchedulerSamples::Table)
                    .col(SchedulerSamples::CreatedAt)
                    .if_not_exists()
                    .to_owned(),
            )
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table(VirtualKeyMcpTools::Table).to_owned())
            .await?;
        manager
            .drop_table(Table::drop().table(McpLogs::Table).to_owned())
            .await?;
        manager
            .drop_table(Table::drop().table(UpstreamMcps::Table).to_owned())
            .await?;
        manager
            .drop_table(Table::drop().table(UsageCounters::Table).to_owned())
            .await?;
        manager
            .drop_table(Table::drop().table(SchedulerSamples::Table).to_owned())
            .await?;
        manager
            .drop_table(Table::drop().table(RequestLogBodies::Table).to_owned())
            .await?;
        manager
            .drop_table(Table::drop().table(RequestLogs::Table).to_owned())
            .await?;
        manager
            .drop_table(
                Table::drop()
                    .table(VirtualKeyRouterPolicies::Table)
                    .to_owned(),
            )
            .await?;
        manager
            .drop_table(Table::drop().table(RouterPolicies::Table).to_owned())
            .await?;
        manager
            .drop_table(Table::drop().table(UpstreamLlms::Table).to_owned())
            .await?;
        manager
            .drop_table(Table::drop().table(VirtualKeys::Table).to_owned())
            .await?;
        manager
            .drop_table(Table::drop().table(Settings::Table).to_owned())
            .await?;
        let mut status_type = Type::drop();
        status_type.if_exists().name(RequestLogStatus::Type);
        manager.drop_type(status_type).await?;
        Ok(())
    }
}
