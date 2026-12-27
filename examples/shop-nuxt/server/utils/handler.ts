import type { H3Event } from 'h3'
import type { z } from 'zod'
import { Refusal } from '../services/refusal'

/** A route whose refusals reach the page as their status and reason. */
export function defineShopHandler<T>(handler: (event: H3Event) => Promise<T>) {
  return defineEventHandler(async (event) => {
    try {
      return await handler(event)
    } catch (error) {
      if (!(error instanceof Refusal)) throw error
      throw createError({ statusCode: error.status, message: error.message, data: error.details })
    }
  })
}

/** The body, once `schema` has checked it. */
export async function readChecked<S extends z.ZodType>(event: H3Event, schema: S): Promise<z.output<S>> {
  const checked = schema.safeParse(await readBody(event))
  if (checked.success) return checked.data
  throw new Refusal(422, {
    reason: 'bad_request',
    problems: checked.error.issues.map(issue => ({ name: issue.path.join('.'), message: issue.message })),
  })
}
