/** What the API says when it refuses a request. `error` names the reason. */
export interface Refusal {
  error: string
  [detail: string]: unknown
}

/** The API answered, and the answer was no. */
export class ApiError extends Error {
  readonly status: number
  readonly body: Refusal

  constructor(status: number, body: Refusal) {
    super(`The API answered ${status} ${body.error}`)
    this.name = 'ApiError'
    this.status = status
    this.body = body
  }
}

/** Whether `error` is the API refusing for one of these reasons. */
export function isRefusal(error: unknown, ...reasons: string[]): error is ApiError {
  return error instanceof ApiError && reasons.includes(error.body.error)
}

async function readRefusal(response: Response): Promise<Refusal> {
  try {
    const body: unknown = await response.json()
    if (typeof body === 'object' && body !== null && 'error' in body) return body as Refusal
  } catch {
    // A proxy in front of the API answers in HTML.
  }
  return { error: 'unavailable' }
}

export async function request<T>(
  method: 'GET' | 'POST' | 'PUT' | 'DELETE',
  path: string,
  body?: unknown,
): Promise<T> {
  const init: RequestInit = { method, headers: { accept: 'application/json' } }
  if (body !== undefined) {
    init.headers = { ...init.headers, 'content-type': 'application/json' }
    init.body = JSON.stringify(body)
  }
  const response = await fetch(`/api${path}`, init)
  if (!response.ok) throw new ApiError(response.status, await readRefusal(response))
  return (await response.json()) as T
}
