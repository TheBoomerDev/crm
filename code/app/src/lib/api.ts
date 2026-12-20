/**
 * Thin typed fetch wrapper for the Rust API.
 *
 * - Same origin in production; Vite proxies /api to 127.0.0.1:8090 in dev.
 * - Errors are normalized to ApiError so screens can render an empty state
 *   instead of a red trace when the backend is not running yet.
 *
 * The backend answers errors as `{ code, status, message }` (see AppError in
 * code/api/src/error.rs and API.md §Convenciones). The older nested shape
 * `{ error: { code, message } }` is still accepted so a proxy or an external
 * service can be wrapped without a second client.
 */
export type ApiErrorBody = {
  /** Flat shape (the real one). */
  code?: string
  status?: number
  message?: string
  /** Nested shape (tolerated for compatibility). */
  error?: string | { code?: string; message?: string; details?: unknown }
  details?: unknown
}

export class ApiError extends Error {
  readonly status: number
  readonly code?: string
  readonly details?: unknown

  constructor(status: number, body: ApiErrorBody) {
    super(ApiError.messageFrom(body))
    this.name = "ApiError"
    this.status = status
    this.code = ApiError.codeFrom(body)
    this.details = body.details
  }

  private static messageFrom(body: ApiErrorBody): string {
    if (typeof body.message === "string" && body.message.trim()) return body.message
    if (typeof body.error === "string" && body.error.trim()) return body.error
    if (body.error && typeof body.error === "object" && body.error.message) {
      return body.error.message
    }
    return "Request failed"
  }

  private static codeFrom(body: ApiErrorBody): string | undefined {
    if (body.code) return body.code
    if (body.error && typeof body.error === "object") return body.error.code
    return undefined
  }

  get isUnauthorized() {
    return this.status === 401
  }

  get isUnreachable() {
    return this.status === 0
  }
}

export const UNAUTHORIZED_EVENT = "crm:unauthorized"
let tokenGetter: (() => Promise<string | null>) | null = null
export function setApiTokenGetter(getter: (() => Promise<string | null>) | null) {
  tokenGetter = getter
}

type RequestOptions = Omit<RequestInit, "body"> & { body?: unknown }

async function request<T>(path: string, options: RequestOptions = {}): Promise<T> {
  const { body, headers, ...rest } = options

  let response: Response
  try {
    const token = tokenGetter ? await tokenGetter().catch(() => null) : null
    response = await fetch(path, {
      credentials: "include",
      ...rest,
      headers: {
        Accept: "application/json",
        ...(body === undefined ? {} : { "Content-Type": "application/json" }),
        ...(token ? { Authorization: `Bearer ${token}` } : {}),
        ...headers,
      },
      body: body === undefined ? undefined : JSON.stringify(body),
    })
  } catch {
    throw new ApiError(0, { error: "Network unavailable", code: "network_error" })
  }

  if (response.status === 401) {
    window.dispatchEvent(new Event(UNAUTHORIZED_EVENT))
  }

  if (!response.ok) {
    const payload = (await response.json().catch(() => null)) as ApiErrorBody | null
    throw new ApiError(
      response.status,
      payload ?? { message: response.statusText || "Request failed" },
    )
  }

  if (response.status === 204) return undefined as T
  return (await response.json()) as T
}

export const api = {
  get: <T>(path: string, options?: RequestOptions) =>
    request<T>(path, { ...options, method: "GET" }),
  post: <T>(path: string, body?: unknown, options?: RequestOptions) =>
    request<T>(path, { ...options, method: "POST", body }),
  patch: <T>(path: string, body?: unknown, options?: RequestOptions) =>
    request<T>(path, { ...options, method: "PATCH", body }),
  delete: <T>(path: string, options?: RequestOptions) =>
    request<T>(path, { ...options, method: "DELETE" }),
}
