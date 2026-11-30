# 1.1.1

## Changed
- Virtual key router-policy and MCP-tool dialogs match the list's batch-delete button layout; Chinese translations use half-width parentheses.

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