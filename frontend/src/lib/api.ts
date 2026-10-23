import { msg } from "@lingui/core/macro"

import { toast } from "@/components/ui/toast"
import { i18n } from "@/lib/i18n"
import { routes } from "@/lib/routes"

const TOKEN_KEY = "token"
const EXPIRED_KEY = "expired_at"

type ApiEnvelope<T> = {
  code: number
  message: string
  data?: T
}

type ApiResponse<T> = {
  message: string
  data: T
}

function getToken() {
  return localStorage.getItem(TOKEN_KEY)
}

export function setAuth(token: string, expiredAt: string) {
  localStorage.setItem(TOKEN_KEY, token)
  localStorage.setItem(EXPIRED_KEY, expiredAt)
}

export function clearAuth() {
  localStorage.removeItem(TOKEN_KEY)
  localStorage.removeItem(EXPIRED_KEY)
}

// Frontend-only check (no backend call): a stored token whose expiry
// (`expired_at`, RFC 3339 from the backend) is still in the future.
export function isAuthenticated() {
  const token = getToken()
  const expiredAt = localStorage.getItem(EXPIRED_KEY)
  if (!token || !expiredAt) {
    return false
  }
  return new Date(expiredAt).getTime() > Date.now()
}

/** A 401 rejection; handled in `apiRequest`'s catch (toast + redirect). */
class UnauthorizedError extends Error {}

// The session-expired toast and redirect must fire once, even when several
// requests fail with 401 together.
let redirecting = false

type ApiRequestInit = RequestInit & {
  /** JSON request body: stringified and sent with a JSON content type. */
  json?: unknown
  /** Query parameters; `undefined` values are skipped (`lang` is always set). */
  params?: Record<string, string | number | boolean | undefined>
}

/**
 * Request the backend API. `path` is relative to `/api` — same origin in
 * production, proxied by Vite in dev. The active UI locale is sent as the
 * `lang` query parameter, so backend messages arrive localized. Business
 * errors come back as HTTP 200 with `code != 0`, so the envelope decides
 * success. Success resolves with `{ message, data }` (message is the
 * backend's localized message); a `204 No Content` success (delete) resolves
 * with an empty message and no data. Any failure is shown as a toast and
 * rethrown. A 401 clears the stored session, shows a toast, and returns to
 * the login page a second later.
 */
export async function apiRequest<T>(
  path: string,
  init?: ApiRequestInit
): Promise<ApiResponse<T>> {
  const { json, params, ...rest } = init ?? {}
  const token = getToken()
  const headers = new Headers(rest.headers)
  if (token) {
    headers.set("Authorization", `Bearer ${token}`)
  }
  if (json !== undefined) {
    headers.set("Content-Type", "application/json")
  }
  const url = new URL(`/api${path}`, location.origin)
  for (const [key, value] of Object.entries(params ?? {})) {
    if (value !== undefined) {
      url.searchParams.set(key, String(value))
    }
  }
  url.searchParams.set("lang", i18n.locale)
  try {
    const rsp = await fetch(url, {
      ...rest,
      headers,
      ...(json !== undefined && { body: JSON.stringify(json) }),
    }).catch(() => {
      throw new Error(i18n._(msg`Network error, please try again`))
    })
    if (!rsp.ok) {
      const status = rsp.status
      if (status === 401) {
        throw new UnauthorizedError(
          i18n._(msg`Session expired, please sign in again`)
        )
      }
      throw new Error(i18n._(msg`Request failed with status ${status}`))
    }
    // A 204 carries no body; report an empty success.
    if (rsp.status === 204) {
      return { message: "", data: undefined as T }
    }
    const body = (await rsp.json().catch(() => {
      throw new Error(i18n._(msg`Unexpected server response`))
    })) as ApiEnvelope<T>
    if (body.code !== 0) {
      throw new Error(body.message || i18n._(msg`Request failed`))
    }
    return { message: body.message, data: body.data as T }
  } catch (error) {
    if (error instanceof UnauthorizedError) {
      // The stored session was rejected: drop it, tell the user, then return
      // to the login page. The full reload also clears any in-memory state
      // of the dead session, and `replace` keeps the dead page out of
      // history.
      clearAuth()
      if (!redirecting) {
        redirecting = true
        toast.add({ title: error.message, type: "error" })
        setTimeout(() => window.location.replace(routes.login), 1000)
      }
    } else {
      const message =
        error instanceof Error ? error.message : i18n._(msg`Request failed`)
      toast.add({ title: message, type: "error" })
    }
    throw error
  }
}
