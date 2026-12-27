/** What the API says when it refuses a request. */
export interface Refusal {
  error: string
  [detail: string]: unknown
}

export class ApiError extends Error {
  readonly status: number
  readonly body: Refusal

  constructor(status: number, body: Refusal) {
    super(`the shop answered ${status} ${body.error}`)
    this.name = 'ApiError'
    this.status = status
    this.body = body
  }
}

/** Whether `error` is the API refusing a request with this code. */
export function isRefusal(error: unknown, code: string): error is ApiError {
  return error instanceof ApiError && error.body.error === code
}

async function request<T>(method: string, path: string, body?: unknown, signal?: AbortSignal): Promise<T> {
  const response = await fetch(`/api${path}`, {
    method,
    signal,
    ...(body === undefined ? {} : { headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) }),
  })
  // Something in front of the API can answer with a page of its own.
  const json = await response.json().catch(() => null)
  if (!response.ok || json === null) throw new ApiError(response.status, json ?? { error: 'not_json' })
  return json as T
}

export const api = {
  get: <T>(path: string, signal?: AbortSignal) => request<T>('GET', path, undefined, signal),
  post: <T>(path: string, body?: unknown) => request<T>('POST', path, body),
  put: <T>(path: string, body: unknown) => request<T>('PUT', path, body),
  delete: <T>(path: string) => request<T>('DELETE', path),
}
