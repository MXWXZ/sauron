use sea_orm_migration::{prelude::*, schema::*};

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
    Enable,
    CreatedAt,
    UpdatedAt,
}

#[derive(DeriveIden)]
enum UpstreamLlms {
    Table,
    ID,
    Name,
    Provider,
    BaseUrl,
    ApiKey,
    Enable,
    LastError,
    ModelSchema,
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

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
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
                    .col(boolean(VirtualKeys::Enable).default(false))
                    .col(timestamp_with_time_zone(VirtualKeys::CreatedAt))
                    .col(timestamp_with_time_zone(VirtualKeys::UpdatedAt))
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
                    .col(string_len(UpstreamLlms::Provider, 64))
                    .col(string_len(UpstreamLlms::BaseUrl, 2048))
                    .col(string(UpstreamLlms::ApiKey))
                    .col(boolean(UpstreamLlms::Enable).default(true))
                    .col(string_null(UpstreamLlms::LastError).default("Unknown"))
                    .col(string(UpstreamLlms::ModelSchema))
                    .col(timestamp_with_time_zone(UpstreamLlms::CreatedAt))
                    .col(timestamp_with_time_zone(UpstreamLlms::UpdatedAt))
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
                    .col(string(RouterPolicies::ModelSchema))
                    .col(string(RouterPolicies::Condition))
                    .col(string(RouterPolicies::Policy))
                    .col(boolean(RouterPolicies::Enable).default(true))
                    .col(string_null(RouterPolicies::LastError).default("Unknown"))
                    .col(timestamp_with_time_zone(RouterPolicies::CreatedAt))
                    .col(timestamp_with_time_zone(RouterPolicies::UpdatedAt))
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
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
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
        Ok(())
    }
}
