use std::collections::BTreeMap;

use actix_cloud::chrono::{DateTime, Utc};
use actix_cloud_extra::HyUuid;
use sea_orm::{IntoMockRow, MockRow, Value};

use crate::core::entity::request_logs;

/// Deterministic UUID for tests.
pub(crate) fn uid(n: u32) -> HyUuid {
    HyUuid::parse(&format!("00000000-0000-4000-8000-{n:012}")).unwrap()
}

/// Fixed UTC timestamp `secs` seconds after the epoch.
pub(crate) fn at(secs: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(secs, 0).unwrap()
}

/// Mock rows built from `models`.
pub(crate) fn rows(models: impl IntoIterator<Item = request_logs::Model>) -> Vec<MockRow> {
    models.into_iter().map(IntoMockRow::into_mock_row).collect()
}

/// Mock row carrying only an `id` column.
pub(crate) fn id_row(id: HyUuid) -> MockRow {
    BTreeMap::from([("id".to_owned(), Value::from(id))]).into_mock_row()
}

/// Mock rows carrying only an `id` column.
pub(crate) fn id_rows(ids: impl IntoIterator<Item = HyUuid>) -> Vec<MockRow> {
    ids.into_iter().map(id_row).collect()
}

/// Mock row carrying a `num_items` count.
pub(crate) fn count_row(n: i64) -> MockRow {
    BTreeMap::from([("num_items".to_owned(), Value::BigInt(Some(n)))]).into_mock_row()
}
