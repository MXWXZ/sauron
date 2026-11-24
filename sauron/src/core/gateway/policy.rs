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

/// Parsed router policy target.
///
/// `<upstream name>.<model id>` selects an upstream and replaces the model;
/// `<upstream name>` selects the upstream and passes the client model through
/// unchanged.
pub(super) struct RawTarget {
    pub upstream_name: String,
    /// Model that replaces the client-requested model; `None` keeps the
    /// client model unchanged.
    pub model: Option<String>,
}

/// Evaluate the policy condition; only a boolean true triggers. Evaluation
/// errors are returned so the caller can record them on the policy.
pub(super) fn condition_matches(
    cel: &CelEngine,
    policy: &router_policies::Model,
    context: &cel::Context,
) -> std::result::Result<bool, String> {
    match cel.eval_in(&policy.condition, context) {
        Ok(Value::Bool(value)) => Ok(value),
        Ok(value) => {
            warn!(
                policy = %policy.name,
                value = ?value,
                "router policy condition did not return a bool, skipping"
            );
            Err(format!("condition did not return a bool: {value:?}"))
        }
        Err(err) => {
            warn!(policy = %policy.name, error = %err, "failed to evaluate router policy condition");
            Err(err.to_string())
        }
    }
}

/// Evaluate the policy expression. Evaluation errors are returned so the
/// caller can record them on the policy.
pub(super) fn evaluate_policy(
    cel: &CelEngine,
    policy: &router_policies::Model,
    context: &cel::Context,
) -> std::result::Result<PolicyDecision, String> {
    match cel.eval_in(&policy.policy, context) {
        Ok(Value::String(value)) => match value.as_str() {
            "reject" => Ok(PolicyDecision::Reject),
            "continue" => Ok(PolicyDecision::Continue),
            "" => Ok(PolicyDecision::Continue),
            target => Ok(PolicyDecision::Targets(vec![target.to_owned()])),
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
                Ok(PolicyDecision::Continue)
            } else {
                Ok(PolicyDecision::Targets(targets))
            }
        }
        Ok(value) => {
            warn!(
                policy = %policy.name,
                value = ?value,
                "router policy returned an unsupported type, skipping"
            );
            Err(format!("unsupported policy result: {value:?}"))
        }
        Err(err) => {
            warn!(policy = %policy.name, error = %err, "failed to evaluate router policy");
            Err(err.to_string())
        }
    }
}

/// Parse a router policy target.
///
/// Splits `<upstream name>.<model id>` at the first dot. A target without a
/// dot is an upstream-only target: the client-requested model is passed
/// through unchanged.
pub(super) fn parse_target(raw: &str) -> Option<RawTarget> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let (upstream_name, model) = match raw.split_once('.') {
        Some((upstream_name, model)) => {
            let upstream_name = upstream_name.trim();
            let model = model.trim();
            if upstream_name.is_empty() || model.is_empty() {
                return None;
            }
            (upstream_name, Some(model.to_owned()))
        }
        None => (raw, None),
    };
    Some(RawTarget {
        upstream_name: upstream_name.to_owned(),
        model,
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
        assert_eq!(target.model.as_deref(), Some("model-1"));
        let target = parse_target(" upstream ").expect("upstream-only target");
        assert_eq!(target.upstream_name, "upstream");
        assert_eq!(target.model, None);
        assert!(parse_target(".model").is_none());
        assert!(parse_target("upstream.").is_none());
        assert!(parse_target("").is_none());
    }

    #[test]
    fn condition_needs_bool_true() {
        let engine = CelEngine::new(16);
        let headers = HashMap::new();
        let context = vars("model", &headers).context(&engine).unwrap();
        assert!(
            condition_matches(
                &engine,
                &policy(r#"model == "model""#, "\"continue\""),
                &context
            )
            .unwrap()
        );
        assert!(
            !condition_matches(
                &engine,
                &policy(r#"model == "other""#, "\"continue\""),
                &context
            )
            .unwrap()
        );
        assert!(condition_matches(&engine, &policy("1", "\"continue\""), &context).is_err());
        assert!(condition_matches(&engine, &policy("missing", "\"continue\""), &context).is_err());
    }

    #[test]
    fn evaluates_decisions() {
        let engine = CelEngine::new(16);
        let headers = HashMap::new();
        let context = vars("model", &headers).context(&engine).unwrap();
        assert!(matches!(
            evaluate_policy(&engine, &policy("true", r#""reject""#), &context).unwrap(),
            PolicyDecision::Reject
        ));
        assert!(matches!(
            evaluate_policy(&engine, &policy("true", r#""continue""#), &context).unwrap(),
            PolicyDecision::Continue
        ));
        match evaluate_policy(&engine, &policy("true", r#""a.b""#), &context).unwrap() {
            PolicyDecision::Targets(targets) => assert_eq!(targets, vec!["a.b"]),
            _ => panic!("expected targets"),
        }
        match evaluate_policy(&engine, &policy("true", r#"["a.b", "c.d"]"#), &context).unwrap() {
            PolicyDecision::Targets(targets) => {
                assert_eq!(targets, vec!["a.b", "c.d"])
            }
            _ => panic!("expected targets"),
        }
        assert!(matches!(
            evaluate_policy(&engine, &policy("true", "[]"), &context).unwrap(),
            PolicyDecision::Continue
        ));
        assert!(evaluate_policy(&engine, &policy("true", "42"), &context).is_err());
        assert!(evaluate_policy(&engine, &policy("true", "missing"), &context).is_err());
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
        )
        .unwrap()
        {
            PolicyDecision::Targets(targets) => assert_eq!(targets, vec!["a.b"]),
            _ => panic!("expected targets"),
        }
        assert!(
            evaluate_policy(
                &engine,
                &policy("true", r#"random([["a.b", 0]])"#),
                &context
            )
            .is_err()
        );
    }
}
