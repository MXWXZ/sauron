use std::collections::HashSet;

use serde::Serialize;

use crate::core::entity::{ModelSchema, router_policies};

/// Response body of `GET /openai/models` and `GET /anthropic/models`.
#[derive(Serialize)]
pub(super) struct ModelList {
    pub(super) object: &'static str,
    pub(super) data: Vec<ModelSchema>,
}

/// Union of the policy model schemas, deduplicated by model id.
///
/// Policies are already ordered by ascending priority; within one policy the
/// schema map is ordered by model id, so the first occurrence wins.
pub(super) fn collect_models(policies: Vec<router_policies::Model>) -> Vec<ModelSchema> {
    let mut seen = HashSet::new();
    let mut models = Vec::new();
    for policy in policies {
        for schema in policy.model_schema.0.into_values() {
            if seen.insert(schema.id.clone()) {
                models.push(schema);
            }
        }
    }
    models
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::core::entity::ModelSchemas;

    fn schema(id: &str) -> ModelSchema {
        ModelSchema {
            id: id.to_owned(),
            extra: Default::default(),
        }
    }

    fn policy(priority: i32, ids: &[&str]) -> router_policies::Model {
        let schemas: BTreeMap<String, ModelSchema> = ids
            .iter()
            .map(|id| ((*id).to_owned(), schema(id)))
            .collect();
        router_policies::Model {
            priority,
            model_schema: ModelSchemas(schemas),
            ..Default::default()
        }
    }

    #[test]
    fn unions_and_dedups_in_priority_order() {
        let models = collect_models(vec![policy(1, &["b", "a"]), policy(2, &["b", "c"])]);
        let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["a", "b", "c"]);
    }
}
