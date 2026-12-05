use std::{collections::HashMap, sync::Arc};

use actix_cloud::tracing::warn;
use anyhow::Result;
use cel::{ExecutionError, Value};

use crate::core::{
    cel::{CelEngine, function_error, random},
    entity::router_policies,
};

/// CEL function that orders targets by scheduler load.
const OPTIMIZE_FUNCTION: &str = "optimize";

/// Variables exposed to router-policy CEL expressions.
pub(super) struct CelVariables<'a> {
    pub model: &'a str,
    pub headers: &'a HashMap<String, String>,
    /// Scheduler load per upstream name, read by [`OPTIMIZE_FUNCTION`].
    pub loads: HashMap<String, i64>,
}

impl CelVariables<'_> {
    /// Bind these variables into a fresh evaluation context.
    pub fn context(self, cel: &CelEngine) -> Result<cel::Context<'static, 'static>> {
        let mut context = cel.context();
        context.add_variable("model", self.model)?;
        context.add_variable("headers", self.headers)?;
        context.add_function("random", random)?;
        let loads = self.loads;
        context.add_function(OPTIMIZE_FUNCTION, move |choices: Value| {
            optimize(&loads, choices)
        })?;
        Ok(context)
    }
}

/// Load-balanced target ordering for router policy expressions: reorder a
/// non-empty list of `<upstream>` or `<upstream>.<model>` targets by the
/// `queued + in_flight` load of their upstream in `loads`, ascending.
/// Upstreams missing from `loads` are idle and count as zero; equally loaded
/// targets are ordered randomly.
fn optimize(loads: &HashMap<String, i64>, choices: Value) -> Result<Value, ExecutionError> {
    let Value::List(choices) = choices else {
        return Err(function_error(
            OPTIMIZE_FUNCTION,
            "expected a list of targets",
        ));
    };
    if choices.is_empty() {
        return Err(function_error(
            OPTIMIZE_FUNCTION,
            "expected at least one target",
        ));
    }
    let mut targets = Vec::with_capacity(choices.len());
    for choice in choices.iter() {
        let Value::String(target) = choice else {
            return Err(function_error(
                OPTIMIZE_FUNCTION,
                "expected a target string",
            ));
        };
        if target.trim().is_empty() {
            return Err(function_error(
                OPTIMIZE_FUNCTION,
                "target must not be empty",
            ));
        }
        // A random tiebreak key shuffles equally loaded targets when sorted.
        targets.push((
            target_load(loads, target),
            rand::random::<u64>(),
            target.clone(),
        ));
    }
    targets.sort_unstable_by_key(|(load, tiebreak, _)| (*load, *tiebreak));
    Ok(Value::List(Arc::new(
        targets
            .into_iter()
            .map(|(_, _, target)| Value::String(target))
            .collect(),
    )))
}

/// Whether `expr` calls the CEL function `function`.
fn references_function(cel: &CelEngine, expr: &str, function: &str) -> bool {
    expr.contains(function)
        && cel
            .compile(expr)
            .is_ok_and(|program| program.references().has_function(function))
}

/// Whether `policy` calls the [`OPTIMIZE_FUNCTION`] CEL function.
pub(super) fn references_optimize(cel: &CelEngine, policy: &router_policies::Model) -> bool {
    references_function(cel, &policy.condition, OPTIMIZE_FUNCTION)
        || references_function(cel, &policy.policy, OPTIMIZE_FUNCTION)
}

/// Whether the policy decision expression orders its targets with
/// [`OPTIMIZE_FUNCTION`].
pub(super) fn orders_with_optimize(cel: &CelEngine, policy: &router_policies::Model) -> bool {
    references_function(cel, &policy.policy, OPTIMIZE_FUNCTION)
}

/// Result of a policy expression.
pub(super) enum PolicyDecision {
    Continue,
    Reject,
    Targets(Vec<String>),
}

/// Parsed router policy target: `<upstream>.<model>` replaces the model, while
/// `<upstream>` passes the client model through.
pub(super) struct RawTarget {
    pub upstream_name: String,
    /// Model that replaces the client-requested model; `None` keeps the
    /// client model unchanged.
    pub model: Option<String>,
}

/// Evaluate the policy condition; only boolean `true` triggers. Errors are
/// returned so the caller can record them on the policy.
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

/// Evaluate the policy expression. Errors are returned so the caller can record
/// them on the policy.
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

/// Split a router policy target at the first dot, trimming its parts.
fn split_target(raw: &str) -> Option<(&str, Option<&str>)> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    match raw.split_once('.') {
        Some((upstream_name, model)) => {
            let upstream_name = upstream_name.trim();
            let model = model.trim();
            (!upstream_name.is_empty() && !model.is_empty()).then_some((upstream_name, Some(model)))
        }
        None => Some((raw, None)),
    }
}

/// Load of the upstream named by a router policy target; a target without a
/// usable upstream name is treated as idle.
fn target_load(loads: &HashMap<String, i64>, target: &str) -> i64 {
    split_target(target)
        .and_then(|(upstream, _)| loads.get(upstream).copied())
        .unwrap_or(0)
}

/// Parse a router policy target, splitting at the first dot; a target without
/// a dot passes the client model through.
pub(super) fn parse_target(raw: &str) -> Option<RawTarget> {
    let (upstream_name, model) = split_target(raw)?;
    Some(RawTarget {
        upstream_name: upstream_name.to_owned(),
        model: model.map(ToOwned::to_owned),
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
        CelVariables {
            model,
            headers,
            loads: HashMap::new(),
        }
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

    #[test]
    fn evaluates_optimize_targets() {
        let engine = CelEngine::new(16);
        let headers = HashMap::new();
        let loads = HashMap::from([("a".to_owned(), 5), ("b".to_owned(), 1)]);
        let context = CelVariables {
            model: "model",
            headers: &headers,
            loads,
        }
        .context(&engine)
        .unwrap();
        match evaluate_policy(
            &engine,
            &policy("true", r#"optimize(["a.model", "b.model"])"#),
            &context,
        )
        .unwrap()
        {
            PolicyDecision::Targets(targets) => assert_eq!(targets, vec!["b.model", "a.model"]),
            _ => panic!("expected targets"),
        }
    }

    #[test]
    fn detects_optimize_references() {
        let engine = CelEngine::new(16);
        assert!(references_optimize(
            &engine,
            &policy("true", r#"optimize(["a.b"])"#)
        ));
        assert!(!references_optimize(&engine, &policy("true", r#"["a.b"]"#)));
        assert!(!references_optimize(
            &engine,
            &policy("true", r#"random([["a.b", 1]])"#)
        ));
        // The `contains` prefilter must not turn a string literal into a hit.
        assert!(!references_optimize(
            &engine,
            &policy("true", r#"model == "optimize""#)
        ));
        assert!(orders_with_optimize(
            &engine,
            &policy("true", r#"optimize(["a.b"])"#)
        ));
        assert!(!orders_with_optimize(
            &engine,
            &policy("true", r#"["a.b"]"#)
        ));
        // Only the decision expression determines the target order.
        assert!(references_optimize(
            &engine,
            &policy(r#"optimize(["a.b"]) == ["a.b"]"#, r#"["a.b"]"#)
        ));
        assert!(!orders_with_optimize(
            &engine,
            &policy(r#"optimize(["a.b"]) == ["a.b"]"#, r#"["a.b"]"#)
        ));
    }

    /// Build a CEL list of target strings.
    fn targets(list: &[&str]) -> Value {
        Value::List(Arc::new(
            list.iter()
                .map(|target| Value::String(Arc::new((*target).to_owned())))
                .collect(),
        ))
    }

    /// Evaluate `optimize` and unwrap the ordered target strings.
    fn optimized(loads: &HashMap<String, i64>, choices: Value) -> Vec<String> {
        let Value::List(ordered) = optimize(loads, choices).expect("valid choices") else {
            panic!("expected a list");
        };
        ordered
            .iter()
            .map(|value| match value {
                Value::String(target) => target.as_str().to_owned(),
                other => panic!("expected a string, got {other:?}"),
            })
            .collect()
    }

    #[test]
    fn optimize_orders_targets_by_load() {
        let loads = HashMap::from([
            ("a".to_owned(), 3),
            ("b".to_owned(), 1),
            ("idle".to_owned(), 0),
        ]);
        assert_eq!(
            optimized(&loads, targets(&["a.model", "b", "idle.model"])),
            ["idle.model", "b", "a.model"]
        );
    }

    #[test]
    fn optimize_treats_unknown_upstreams_as_idle() {
        let loads = HashMap::from([("busy".to_owned(), 2)]);
        assert_eq!(
            optimized(&loads, targets(&["busy.model", "unknown.model"])),
            ["unknown.model", "busy.model"]
        );
    }

    #[test]
    fn optimize_shuffles_equally_loaded_targets() {
        let loads = HashMap::from([("a".to_owned(), 1), ("b".to_owned(), 1)]);
        let choices = targets(&["a.model", "b.model"]);
        let mut saw_a_first = false;
        let mut saw_b_first = false;
        for _ in 0..64 {
            let ordered = optimized(&loads, choices.clone());
            let mut sorted = ordered.clone();
            sorted.sort();
            assert_eq!(sorted, ["a.model", "b.model"]);
            if ordered[0] == "a.model" {
                saw_a_first = true;
            } else {
                saw_b_first = true;
            }
            if saw_a_first && saw_b_first {
                return;
            }
        }
        panic!("equally loaded targets were never ordered randomly");
    }

    #[test]
    fn optimize_rejects_invalid_choices() {
        let loads = HashMap::new();
        let invalid = [
            Value::Int(1),
            Value::List(Arc::new(vec![])),
            targets(&[""]),
            targets(&["   "]),
            Value::List(Arc::new(vec![Value::Int(1)])),
        ];
        for choices in invalid {
            assert!(
                matches!(
                    optimize(&loads, choices),
                    Err(ExecutionError::FunctionError { .. })
                ),
                "expected a function error"
            );
        }
    }
}
