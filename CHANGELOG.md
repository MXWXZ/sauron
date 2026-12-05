# 1.1.2

## Changed
- `native_first` keeps `optimize`'s load order when every native upstream is at its concurrency limit, letting an idle converted upstream take traffic.

# 1.1.1

## New
- The upstream LLM list returns current in-flight attempts, concurrency limit and load.
- The upstream LLM list shows the current load (in-flight / concurrency, ∞ when unlimited) in place of the creation time.
- Upstream LLM rows open a trend dialog that switches between LLM request statistics and scheduler load, sharing one time range.

## Changed
- Virtual key router-policy and MCP-tool dialogs match the list's batch-delete button layout; Chinese translations use half-width parentheses.
- Batch edit of upstream LLMs sends only the fields changed in the form.
- Statistics grouped by upstream, virtual key or tool exclude disabled entities; tool groups follow the parent MCP's enable state.
- Scheduler dashboard load shows ∞ for upstreams with unlimited concurrency.

## Fixed
- `count_tokens` self-tests now retry with a placeholder `max_tokens` for providers that require it.

# 1.1.0

## New
- Upstream LLMs support per-model endpoint overrides (`model_endpoints`).
- Upstream LLMs support batch create (one shared configuration plus per-row name/api_key) and batch update (one shared field patch).

## Changed
- Unified `from`/`to` time ranges to left-closed, right-open across list and statistics endpoints.

## Fixed
- Fixed duplicate React keys when opening multiple CRUD dialogs on the same page.

# 1.0.0
The first version.