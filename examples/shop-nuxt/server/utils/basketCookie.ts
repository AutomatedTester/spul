import { deleteCookie, getCookie, type H3Event, setCookie } from 'h3'
import { z } from 'zod'

const NAME = 'basket'
const THIRTY_DAYS = 60 * 60 * 24 * 30

/** Which basket is this browser's. */
export function getBasketId(event: H3Event): string | undefined {
  return z.uuid().safeParse(getCookie(event, NAME)).data
}

export function setBasketId(event: H3Event, id: string) {
  setCookie(event, NAME, id, {
    httpOnly: true,
    sameSite: 'lax',
    secure: useRuntimeConfig(event).cookieSecure,
    maxAge: THIRTY_DAYS,
    path: '/',
  })
}

export function clearBasketId(event: H3Event) {
  deleteCookie(event, NAME, { path: '/' })
}
