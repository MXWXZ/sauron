use sea_orm_migration::{prelude::*, schema::*};

#[derive(DeriveIden)]
enum UpstreamLlms {
    Table,
    ModelEndpoints,
}

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .alter_table(
                Table::alter()
                    .table(UpstreamLlms::Table)
                    .add_column(
                        json_binary(UpstreamLlms::ModelEndpoints)
                            .default(Expr::cust("'{}'::jsonb"))
                            .check(Check::named(
                                "ck_upstream_llms_model_endpoints_object",
                                Expr::cust("jsonb_typeof(model_endpoints) = 'object'"),
                            )),
                    )
                    .to_owned(),
            )
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // PostgreSQL drops constraints that reference a dropped column.
        manager
            .alter_table(
                Table::alter()
                    .table(UpstreamLlms::Table)
                    .drop_column(UpstreamLlms::ModelEndpoints)
                    .to_owned(),
            )
            .await?;
        Ok(())
    }
}
