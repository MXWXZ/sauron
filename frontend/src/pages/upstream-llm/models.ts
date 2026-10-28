import type { UpstreamLlmModelSchema, UpstreamLlmProvider } from "./api.ts"

/** Body of a provider's model-list response. */
type ProviderModelsResponse = {
  data?: unknown
}

/** Keep only entries that are objects with a non-empty string `id`. */
function isProviderModel(value: unknown): value is UpstreamLlmModelSchema {
  return (
    typeof value === "object" &&
    value !== null &&
    !Array.isArray(value) &&
    typeof (value as { id?: unknown }).id === "string" &&
    (value as { id: string }).id !== ""
  )
}

/** Join a provider base URL and an endpoint path. */
export function providerUrl(baseUrl: string, path: string) {
  return `${baseUrl.trim().replace(/\/+$/, "")}${path}`
}

/** Chat endpoint of the given provider, shown by the form's URL preview. */
export function chatEndpointUrl(
  provider: UpstreamLlmProvider,
  baseUrl: string
) {
  return providerUrl(
    baseUrl,
    provider === "anthropic" ? "/messages" : "/chat/completions"
  )
}

/** Default Model URL; empty while the base URL is still empty. */
export function modelsEndpointUrl(baseUrl: string) {
  return baseUrl.trim() === "" ? "" : providerUrl(baseUrl, "/models")
}

/**
 * Fetch the model entries listed by `modelsUrl` (the form's Model URL,
 * `<baseUrl>/models` unless edited), directly from the provider rather than
 * through the Sauron backend. Each entry keeps every field of the response so
 * it can be stored as the model's schema. Anthropic expects `x-api-key` plus a
 * version header and refuses browser requests unless the
 * direct-browser-access opt-in is sent; OpenAI uses a bearer token. Throws on
 * network/CORS errors, non-2xx responses, or a body without model entries.
 */
export async function fetchProviderModels(
  provider: UpstreamLlmProvider,
  modelsUrl: string,
  apiKey: string,
  signal?: AbortSignal
): Promise<UpstreamLlmModelSchema[]> {
  const key = apiKey.trim()
  const headers: Record<string, string> = { Accept: "application/json" }
  if (provider === "anthropic") {
    headers["x-api-key"] = key
    headers["anthropic-version"] = "2023-06-01"
    // Anthropic rejects browser requests without this opt-in header.
    headers["anthropic-dangerous-direct-browser-access"] = "true"
  } else {
    headers.Authorization = `Bearer ${key}`
  }
  const url = modelsUrl.trim()
  const response = await fetch(url, { headers, signal })
  if (!response.ok) {
    throw new Error(`Failed to fetch models (HTTP ${response.status})`)
  }
  const body = (await response
    .json()
    .catch(() => null)) as ProviderModelsResponse | null
  const models = Array.isArray(body?.data)
    ? body.data.filter(isProviderModel)
    : []
  if (models.length === 0) {
    throw new Error("The models response contained no model entries")
  }
  // Providers normally return unique ids; if one repeats, keep its last entry
  // (the latest schema wins).
  return [...new Map(models.map((model) => [model.id, model])).values()]
}
