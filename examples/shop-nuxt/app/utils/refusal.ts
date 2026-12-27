import { FetchError } from 'ofetch'

/** Why the server said no, or undefined when it could not say. */
export function refusalOf(error: unknown): { reason: string, [detail: string]: unknown } | undefined {
  return error instanceof FetchError ? error.data?.data : undefined
}
