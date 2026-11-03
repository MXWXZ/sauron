use std::{
    num::NonZeroUsize,
    sync::{Arc, Mutex, MutexGuard},
};

use actix_cloud::anyhow;
use cel::{Context, Env, ParseErrors, Program, extensions};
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
    pub fn eval_in(&self, expr: &str, context: &Context) -> anyhow::Result<cel::Value> {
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

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use cel::{Context, Value};

    use super::CelEngine;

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
}
