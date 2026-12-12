// Client for Scatter's own sync server (the Rust app in /server).
//
// The base URL is baked in at build time by vite.config.ts: http://localhost:9189
// in development, https://scapi.neokit.org on Vercel deployments, or VITE_API_URL
// if that's set (to point either one somewhere else).

export const API_URL: string = __SCATTER_API_URL__.replace(/\/+$/, '')

export class ApiError extends Error {
  readonly status: number
  readonly code: string | undefined

  constructor(status: number, message: string, code?: string) {
    super(message)
    this.status = status
    this.code = code
  }
}

let authToken: string | null = null
let unauthorizedHandler: (() => void) | null = null

export function setAuthToken(token: string | null) {
  authToken = token
}

/** Called when an authenticated request comes back 401 - i.e. the session expired
 * or this device was kicked from another one. */
export function onUnauthorized(handler: () => void) {
  unauthorizedHandler = handler
}

interface RequestOptions {
  method?: 'GET' | 'POST' | 'PUT' | 'DELETE'
  /** Sent as a JSON body. */
  json?: unknown
  /** Sent as-is (e.g. an image blob). */
  body?: Blob
  /** How to read a successful response. Defaults to JSON (or undefined for 204). */
  as?: 'json' | 'blob'
}

export async function api<T = void>(path: string, options: RequestOptions = {}): Promise<T> {
  const headers: Record<string, string> = {}
  const sentToken = authToken
  if (sentToken) headers.Authorization = `Bearer ${sentToken}`

  let body: BodyInit | undefined
  if (options.json !== undefined) {
    headers['Content-Type'] = 'application/json'
    body = JSON.stringify(options.json)
  } else if (options.body) {
    headers['Content-Type'] = options.body.type || 'application/octet-stream'
    body = options.body
  }

  let res: Response
  try {
    res = await fetch(`${API_URL}${path}`, { method: options.method ?? 'GET', headers, body })
  } catch {
    throw new ApiError(0, "Couldn't reach the sync server. Check your connection and try again.")
  }

  if (!res.ok) {
    let message = `Request failed (${res.status})`
    let code: string | undefined
    try {
      const payload = (await res.json()) as { error?: string; code?: string }
      if (payload.error) message = payload.error
      code = payload.code
    } catch {
      // non-JSON error body (e.g. from a reverse proxy) - keep the generic message
    }
    // Only treat it as "signed out" if this request carried the token that's still current,
    // so a stale request finishing after a re-login can't sign the new session out.
    if (res.status === 401 && sentToken && sentToken === authToken) unauthorizedHandler?.()
    throw new ApiError(res.status, message, code)
  }

  if (options.as === 'blob') return (await res.blob()) as T
  if (res.status === 204) return undefined as T
  return (await res.json()) as T
}
