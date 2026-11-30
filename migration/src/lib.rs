pub use sea_orm_migration::prelude::*;

mod m20260924_000001_init;
mod m20261130_000001_add_model_endpoints;

pub struct Migrator;

#[async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![
            Box::new(m20260924_000001_init::Migration),
            Box::new(m20261130_000001_add_model_endpoints::Migration),
        ]
    }
}
