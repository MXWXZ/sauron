/** Character cap of the endpoint shown under the provider badge in the list. */
export const ENDPOINT_MAX_CHARS = 16
/** Character cap of the raw path shown in the detail dialog. */
export const PATH_MAX_CHARS = 32

/**
 * Path without its provider prefix, where the `v1` segment is optional, e.g.
 * `/anthropic/v1/messages` and `/openai/messages` both yield `messages`.
 * A path without a known provider prefix is returned unchanged.
 */
export function stripProviderPrefix(path: string): string {
  const segments = path.split("/").filter(Boolean)
  if (segments[0] !== "anthropic" && segments[0] !== "openai") {
    return path
  }
  const rest = segments[1] === "v1" ? segments.slice(2) : segments.slice(1)
  return rest.length > 0 ? rest.join("/") : path
}

/** Endpoint display aliases, keyed by the stripped path. */
const ENDPOINT_ALIASES: Record<string, string> = {
  "chat/completions": "chat",
}

/** Short display label of a stripped endpoint; unaliased values are unchanged. */
export function endpointLabel(endpoint: string): string {
  return ENDPOINT_ALIASES[endpoint] ?? endpoint
}

/** Cut `text` to `max` characters, marking the cut with an ellipsis. */
export function truncateText(text: string, max: number): string {
  return text.length > max ? `${text.slice(0, max)}…` : text
}
