use std::collections::HashMap;

use actix_cloud::tracing::warn;
use anyhow::Result;
use cel::Value;

use crate::core::{
    cel::{CelEngine, random},
    entity::router_policies,
};

/// Variables exposed to router-policy CEL expressions.
pub(super) struct CelVariables<'a> {
    pub model: &'a str,
    pub headers: &'a HashMap<String, String>,
}

impl CelVariables<'_> {
    /// Bind these variables into a fresh evaluation context.
    pub fn context(&self, cel: &CelEngine) -> Result<cel::Context<'static, 'static>> {
        let mut context = cel.context();
        context.add_variable("model", self.model)?;
        context.add_variable("headers", self.headers)?;
        context.add_function("random", random)?;
        Ok(context)
    }
}

/// Result of a policy expression.
pub(super) enum PolicyDecision {
    Continue,
    Reject,
    Targets(Vec<String>),
}

/// Parsed `<upstream name>.<model id>` target.
pub(super) struct RawTarget {
    pub upstream_name: String,
    pub model: String,
}

/// Evaluate the policy condition; only a boolean true triggers.
pub(super) fn condition_matches(
    cel: &CelEngine,
    policy: &router_policies::Model,
    context: &cel::Context,
) -> bool {
    match cel.eval_in(&policy.condition, context) {
        Ok(Value::Bool(value)) => value,
        Ok(value) => {
            warn!(
                policy = %policy.name,
                value = ?value,
                "router policy condition did not return a bool, skipping"
            );
            false
        }
        Err(err) => {
            warn!(policy = %policy.name, error = %err, "failed to evaluate router policy condition");
            false
        }
    }
}

/// Evaluate the policy expression.
pub(super) fn evaluate_policy(
    cel: &CelEngine,
    policy: &router_policies::Model,
    context: &cel::Context,
) -> PolicyDecision {
    match cel.eval_in(&policy.policy, context) {
        Ok(Value::String(value)) => match value.as_str() {
            "reject" => PolicyDecision::Reject,
            "continue" => PolicyDecision::Continue,
            "" => PolicyDecision::Continue,
            target => PolicyDecision::Targets(vec![target.to_owned()]),
        },
        Ok(Value::List(values)) => {
            let targets: Vec<String> = values
                .iter()
                .filter_map(|value| match value {
                    Value::String(target) if !target.is_empty() => Some(target.as_str().to_owned()),
                    other => {
                        warn!(
                            policy = %policy.name,
                            value = ?other,
                            "ignoring non-string router policy target"
                        );
                        None
                    }
                })
                .collect();
            if targets.is_empty() {
                PolicyDecision::Continue
            } else {
                PolicyDecision::Targets(targets)
            }
        }
        Ok(value) => {
            warn!(
                policy = %policy.name,
                value = ?value,
                "router policy returned an unsupported type, skipping"
            );
            PolicyDecision::Continue
        }
        Err(err) => {
            warn!(policy = %policy.name, error = %err, "failed to evaluate router policy");
            PolicyDecision::Continue
        }
    }
}

/// Split `<upstream name>.<model id>` at the first dot.
pub(super) fn parse_target(raw: &str) -> Option<RawTarget> {
    let raw = raw.trim();
    let (upstream_name, model) = raw.split_once('.')?;
    if upstream_name.is_empty() || model.is_empty() {
        return None;
    }
    Some(RawTarget {
        upstream_name: upstream_name.to_owned(),
        model: model.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn policy(condition: &str, policy: &str) -> router_policies::Model {
        router_policies::Model {
            name: "test".to_owned(),
            condition: condition.to_owned(),
            policy: policy.to_owned(),
            ..Default::default()
        }
    }

    fn vars<'a>(model: &'a str, headers: &'a HashMap<String, String>) -> CelVariables<'a> {
        CelVariables { model, headers }
    }

    #[test]
    fn parses_targets() {
        let target = parse_target(" upstream.model-1 ").expect("target");
        assert_eq!(target.upstream_name, "upstream");
        assert_eq!(target.model, "model-1");
        assert!(parse_target("no-dot").is_none());
        assert!(parse_target(".model").is_none());
        assert!(parse_target("upstream.").is_none());
    }

    #[test]
    fn condition_needs_bool_true() {
        let engine = CelEngine::new(16);
        let headers = HashMap::new();
        let context = vars("model", &headers).context(&engine).unwrap();
        assert!(condition_matches(
            &engine,
            &policy(r#"model == "model""#, "\"continue\""),
            &context
        ));
        assert!(!condition_matches(
            &engine,
            &policy(r#"model == "other""#, "\"continue\""),
            &context
        ));
        assert!(!condition_matches(
            &engine,
            &policy("1", "\"continue\""),
            &context
        ));
        assert!(!condition_matches(
            &engine,
            &policy("missing", "\"continue\""),
            &context
        ));
    }

    #[test]
    fn evaluates_decisions() {
        let engine = CelEngine::new(16);
        let headers = HashMap::new();
        let context = vars("model", &headers).context(&engine).unwrap();
        assert!(matches!(
            evaluate_policy(&engine, &policy("true", r#""reject""#), &context),
            PolicyDecision::Reject
        ));
        assert!(matches!(
            evaluate_policy(&engine, &policy("true", r#""continue""#), &context),
            PolicyDecision::Continue
        ));
        match evaluate_policy(&engine, &policy("true", r#""a.b""#), &context) {
            PolicyDecision::Targets(targets) => assert_eq!(targets, vec!["a.b"]),
            _ => panic!("expected targets"),
        }
        match evaluate_policy(&engine, &policy("true", r#"["a.b", "c.d"]"#), &context) {
            PolicyDecision::Targets(targets) => {
                assert_eq!(targets, vec!["a.b", "c.d"])
            }
            _ => panic!("expected targets"),
        }
        assert!(matches!(
            evaluate_policy(&engine, &policy("true", "[]"), &context),
            PolicyDecision::Continue
        ));
        assert!(matches!(
            evaluate_policy(&engine, &policy("true", "42"), &context),
            PolicyDecision::Continue
        ));
        assert!(matches!(
            evaluate_policy(&engine, &policy("true", "missing"), &context),
            PolicyDecision::Continue
        ));
    }

    #[test]
    fn evaluates_random_target() {
        let engine = CelEngine::new(16);
        let headers = HashMap::new();
        let context = vars("model", &headers).context(&engine).unwrap();
        match evaluate_policy(
            &engine,
            &policy("true", r#"random([["a.b", 1]])"#),
            &context,
        ) {
            PolicyDecision::Targets(targets) => assert_eq!(targets, vec!["a.b"]),
            _ => panic!("expected targets"),
        }
    }
}
