use std::{
    num::NonZeroUsize,
    sync::{Arc, Mutex, MutexGuard},
};

use anyhow::Result;
use cel::{Context, Env, ExecutionError, ParseErrors, Program, Value, extensions};
use lru::LruCache;

/// Shared CEL environment and compiled-program cache.
pub struct CelEngine {
    env: Arc<Env>,
    programs: Mutex<LruCache<String, Arc<Program>>>,
}

impl CelEngine {
    /// Build the engine with the standard library and every shipped extension
    /// library registered, keeping at most `max_cel_items` compiled programs.
    pub fn new(max_cel_items: u64) -> Self {
        let mut env = Env::stdlib();
        env.add_extension(extensions::encoders)
            .expect("failed to register the CEL encoders extension");
        env.add_extension(extensions::lists)
            .expect("failed to register the CEL lists extension");
        env.add_extension(extensions::math)
            .expect("failed to register the CEL math extension");
        env.add_extension(extensions::strings)
            .expect("failed to register the CEL strings extension");
        Self {
            env: Arc::new(env),
            programs: Mutex::new(LruCache::new(Self::normalize_max(max_cel_items))),
        }
    }

    /// Compile `expr`, reusing a previously compiled program when the same
    /// source was compiled before.
    pub fn compile(&self, expr: &str) -> Result<Arc<Program>, ParseErrors> {
        if let Some(program) = self.cache().get(expr) {
            return Ok(program.clone());
        }
        let program = Arc::new(self.env.compile(expr)?);
        self.cache().put(expr.to_owned(), program.clone());
        Ok(program)
    }

    /// Check that `expr` parses without adding it to the program cache.
    pub fn check(&self, expr: &str) -> Result<(), ParseErrors> {
        self.env.compile(expr).map(|_| ())
    }

    /// Create a fresh evaluation context bound to this engine's environment.
    pub fn context(&self) -> Context<'static, 'static> {
        Context::with_env(self.env.clone())
    }

    /// Evaluate `expr` in an existing context.
    pub fn eval_in(&self, expr: &str, context: &Context) -> Result<cel::Value> {
        let program = self.compile(expr)?;
        Ok(program.execute(context)?)
    }

    /// Change the maximum number of cached programs.
    pub fn set_max(&self, max_cel_items: u64) {
        self.cache().resize(Self::normalize_max(max_cel_items));
    }

    /// Drop every cached compiled program.
    pub fn clear(&self) {
        self.cache().clear();
    }

    fn cache(&self) -> MutexGuard<'_, LruCache<String, Arc<Program>>> {
        self.programs.lock().expect("CEL program cache poisoned")
    }

    fn normalize_max(max_cel_items: u64) -> NonZeroUsize {
        let max = usize::try_from(max_cel_items).unwrap_or(usize::MAX).max(1);
        NonZeroUsize::new(max).expect("CEL program cache size is zero")
    }
}

/// Random choice for router policy expressions.
///
/// The argument is a non-empty list of `[target, weight]` pairs, where
/// `target` is a non-empty string and `weight` a positive integer. One target
/// is returned, chosen with probability proportional to its weight, e.g.
/// `random([["up-a.model", 40], ["up-b.model", 50], ["up-c.model", 10]])`.
pub fn random(choices: Value) -> Result<Value, ExecutionError> {
    let choices = parse_weighted(choices)?;
    // `rand::random::<f64>()` is uniform in `[0, 1)`.
    Ok(Value::String(pick_weighted(&choices, rand::random())))
}

/// Parse the `weighted` argument into `(target, weight)` pairs.
fn parse_weighted(choices: Value) -> Result<Vec<(Arc<String>, i64)>, ExecutionError> {
    let Value::List(choices) = choices else {
        return Err(random_error("expected a list of [target, weight] pairs"));
    };
    if choices.is_empty() {
        return Err(random_error("expected at least one [target, weight] pair"));
    }
    choices
        .iter()
        .map(|choice| {
            let Value::List(pair) = choice else {
                return Err(random_error("expected a [target, weight] pair"));
            };
            let [Value::String(target), Value::Int(weight)] = pair.as_slice() else {
                return Err(random_error(
                    "expected a [target, weight] pair of a string and an integer",
                ));
            };
            if target.is_empty() {
                return Err(random_error("target must not be empty"));
            }
            if *weight <= 0 {
                return Err(random_error("weight must be a positive integer"));
            }
            Ok((target.clone(), *weight))
        })
        .collect()
}

/// Pick a target from `choices` for a roll in `[0, 1)`, where each target is
/// chosen with probability proportional to its positive weight.
fn pick_weighted(choices: &[(Arc<String>, i64)], roll: f64) -> Arc<String> {
    let total: i128 = choices.iter().map(|(_, weight)| i128::from(*weight)).sum();
    // `roll` is in `[0, 1)`, so `point` is in `[0, total)`; the clamp only
    // guards against float rounding at the upper bound.
    let point = ((roll * total as f64) as i128).min(total - 1);
    let mut accumulated = 0;
    for (target, weight) in choices {
        accumulated += i128::from(*weight);
        if point < accumulated {
            return target.clone();
        }
    }
    // Unreachable: `point < total` and the weights sum to `total`.
    choices
        .last()
        .expect("weighted choices are never empty")
        .0
        .clone()
}

/// Build an execution error of the `random` function.
fn random_error(message: &str) -> ExecutionError {
    ExecutionError::FunctionError {
        function: "random".to_owned(),
        message: message.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::HashMap, sync::Arc};

    use cel::{Context, ExecutionError, Value};

    use super::{CelEngine, pick_weighted, random};

    /// Compile `expr` with the engine environment and evaluate it with `model`
    /// bound to `value`.
    fn eval(engine: &CelEngine, expr: &str, value: &str) -> Value {
        let program = engine
            .compile(expr)
            .unwrap_or_else(|err| panic!("failed to compile `{expr}`: {err}"));
        let mut context = Context::with_env(engine.env.clone());
        context
            .add_variable("model", value)
            .unwrap_or_else(|err| panic!("failed to bind `model` for `{expr}`: {err}"));
        program
            .execute(&context)
            .unwrap_or_else(|err| panic!("failed to execute `{expr}`: {err}"))
    }

    #[test]
    fn supports_string_operators() {
        let engine = CelEngine::new(128);
        let cases = [
            (r#"model == "test""#, "test", true),
            (r#"model == "test""#, "other", false),
            (r#"model != "test""#, "other", true),
            (r#"model != "test""#, "test", false),
            (r#"model in ["abc", "def"]"#, "abc", true),
            (r#"model in ["abc", "def"]"#, "xyz", false),
            (r#"!(model in ["abc", "def"])"#, "xyz", true),
            (r#"!(model in ["abc", "def"])"#, "abc", false),
            (r#"model.contains("aa")"#, "baab", true),
            (r#"model.contains("aa")"#, "bb", false),
            (r#"model.startsWith("bb")"#, "bbcc", true),
            (r#"model.startsWith("bb")"#, "aabb", false),
            (r#"model.endsWith("cc")"#, "aacc", true),
            (r#"model.endsWith("cc")"#, "aabb", false),
            (r#"model.matches("[a-z]+")"#, "abc", true),
            (r#"model.matches("[a-z]+")"#, "ABC", false),
        ];
        for (expr, model, expected) in cases {
            assert_eq!(
                eval(&engine, expr, model),
                Value::Bool(expected),
                "`{expr}` with model = {model:?}"
            );
        }
    }

    #[test]
    fn eval_binds_model_and_headers() {
        let engine = CelEngine::new(8);
        let headers = HashMap::from([("x-test".to_owned(), "abc".to_owned())]);
        let mut context = engine.context();
        context.add_variable("model", "m").unwrap();
        context.add_variable("headers", &headers).unwrap();
        let value = engine
            .eval_in(r#"model == "m" && headers["x-test"] == "abc""#, &context)
            .unwrap();
        assert_eq!(value, Value::Bool(true));
    }

    #[test]
    fn random_picks_by_cumulative_weight() {
        let choices = [
            (Arc::new("a".to_owned()), 40),
            (Arc::new("b".to_owned()), 50),
            (Arc::new("c".to_owned()), 10),
        ];
        assert_eq!(pick_weighted(&choices, 0.0).as_str(), "a");
        assert_eq!(pick_weighted(&choices, 0.399).as_str(), "a");
        assert_eq!(pick_weighted(&choices, 0.4).as_str(), "b");
        assert_eq!(pick_weighted(&choices, 0.899).as_str(), "b");
        assert_eq!(pick_weighted(&choices, 0.9).as_str(), "c");
        assert_eq!(pick_weighted(&choices, 0.999_999).as_str(), "c");
    }

    #[test]
    fn random_normalizes_weights() {
        let choices = [(Arc::new("a".to_owned()), 1), (Arc::new("b".to_owned()), 3)];
        assert_eq!(pick_weighted(&choices, 0.0).as_str(), "a");
        assert_eq!(pick_weighted(&choices, 0.249).as_str(), "a");
        assert_eq!(pick_weighted(&choices, 0.25).as_str(), "b");
        assert_eq!(pick_weighted(&choices, 0.999).as_str(), "b");
    }

    #[test]
    fn random_returns_one_of_the_targets() {
        let choices = Value::List(Arc::new(vec![
            Value::List(Arc::new(vec![
                Value::String(Arc::new("a.model".to_owned())),
                Value::Int(1),
            ])),
            Value::List(Arc::new(vec![
                Value::String(Arc::new("b.model".to_owned())),
                Value::Int(1),
            ])),
        ]));
        let value = random(choices).expect("valid choices");
        let Value::String(target) = value else {
            panic!("expected a string, got {value:?}");
        };
        assert!(target.as_str() == "a.model" || target.as_str() == "b.model");
    }

    #[test]
    fn random_rejects_invalid_choices() {
        let pair = |target: Value, weight: Value| Value::List(Arc::new(vec![target, weight]));
        let invalid = [
            Value::Int(1),
            Value::List(Arc::new(vec![])),
            Value::List(Arc::new(vec![Value::String(Arc::new("a".to_owned()))])),
            Value::List(Arc::new(vec![pair(Value::Int(1), Value::Int(2))])),
            Value::List(Arc::new(vec![pair(
                Value::String(Arc::new(String::new())),
                Value::Int(1),
            )])),
            Value::List(Arc::new(vec![pair(
                Value::String(Arc::new("a".to_owned())),
                Value::Int(0),
            )])),
            Value::List(Arc::new(vec![pair(
                Value::String(Arc::new("a".to_owned())),
                Value::Int(-1),
            )])),
            Value::List(Arc::new(vec![pair(
                Value::String(Arc::new("a".to_owned())),
                Value::Float(1.0),
            )])),
        ];
        for choices in invalid {
            assert!(
                matches!(random(choices), Err(ExecutionError::FunctionError { .. })),
                "expected a function error"
            );
        }
    }
}
