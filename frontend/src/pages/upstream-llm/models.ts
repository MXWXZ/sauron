import type { UpstreamLlmProvider } from "./api.ts"

/** Minimal shape shared by the OpenAI and Anthropic model-list responses. */
type ProviderModelsResponse = {
  data?: Array<{ id?: unknown }>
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
 * Fetch the model ids listed by `modelsUrl` (the form's Model URL,
 * `<baseUrl>/models` unless edited), directly from the provider rather than
 * through the Sauron backend. Anthropic expects `x-api-key` plus a version
 * header and refuses browser requests unless the direct-browser-access opt-in
 * is sent; OpenAI uses a bearer token. Throws on network/CORS errors, non-2xx
 * responses, or a body without model ids.
 */
export async function fetchProviderModels(
  provider: UpstreamLlmProvider,
  modelsUrl: string,
  apiKey: string
): Promise<string[]> {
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
  const response = await fetch(url, { headers })
  if (!response.ok) {
    throw new Error(`Failed to fetch models (HTTP ${response.status})`)
  }
  const body = (await response
    .json()
    .catch(() => null)) as ProviderModelsResponse | null
  const models = (body?.data ?? [])
    .map((item) => item?.id)
    .filter((id): id is string => typeof id === "string" && id !== "")
  if (models.length === 0) {
    throw new Error("The models response contained no model ids")
  }
  // Providers normally return unique ids; deduplicate defensively anyway.
  return [...new Set(models)]
}
