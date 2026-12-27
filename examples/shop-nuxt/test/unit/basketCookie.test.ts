import { createApp, defineEventHandler, type EventHandler, toWebHandler } from 'h3'
import { afterEach, expect, it, vi } from 'vitest'
import { clearBasketId, getBasketId, setBasketId } from '../../server/utils/basketCookie'

const ID = '7f3f0a52-8d8e-4b0e-9f0e-0d6f6d1f2a11'
const answer = (handler: EventHandler, cookie = '') =>
  toWebHandler(createApp().use(defineEventHandler(handler)))(new Request('http://shop/', { headers: { cookie } }))
const setting = (event: Parameters<EventHandler>[0]) => {
  setBasketId(event, ID)
  return 'ok'
}

afterEach(() => void vi.unstubAllGlobals())

it('outlives the browser being closed, and is kept from scripts', async () => {
  vi.stubGlobal('useRuntimeConfig', () => ({ cookieSecure: false }))
  const response = await answer(setting)
  expect(response.headers.get('set-cookie'))
    .toBe(`basket=${ID}; Max-Age=2592000; Path=/; HttpOnly; SameSite=Lax`)
})

it('is only sent over HTTPS where the shop is told so', async () => {
  vi.stubGlobal('useRuntimeConfig', () => ({ cookieSecure: true }))
  expect((await answer(setting)).headers.get('set-cookie')).toContain('; Secure')
})

it('is read again, unless it is not one of ours', async () => {
  const read = async (cookie: string) => (await answer(event => ({ id: getBasketId(event) }), cookie)).json()
  expect(await read(`basket=${ID}`)).toEqual({ id: ID })
  expect(await read('basket=1%20or%201')).toEqual({})
})

it('goes when the basket is paid for', async () => {
  const response = await answer((event) => {
    clearBasketId(event)
    return 'ok'
  })
  expect(response.headers.get('set-cookie')).toContain('basket=; Max-Age=0')
})
