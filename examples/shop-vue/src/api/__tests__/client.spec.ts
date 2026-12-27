import { http, HttpResponse } from 'msw'
import { expect, it } from 'vitest'
import { server } from '@/__tests__/api'
import { isRefusal, request } from '../client'

it('throws the reason the API gives', async () => {
  server.use(
    http.get('/api/thing', () => HttpResponse.json({ error: 'gone', order: 7 }, { status: 409 })),
  )
  const error = await request('GET', '/thing').catch((error: unknown) => error)
  expect(isRefusal(error, 'gone')).toBe(true)
  expect(isRefusal(error, 'other')).toBe(false)
  expect(error).toMatchObject({ status: 409, body: { order: 7 } })
})

it('has a reason of its own for an answer that is not JSON', async () => {
  server.use(
    http.get('/api/thing', () => new HttpResponse('<h1>Bad gateway</h1>', { status: 502 })),
  )
  await expect(request('GET', '/thing')).rejects.toMatchObject({
    status: 502,
    body: { error: 'unavailable' },
  })
})
