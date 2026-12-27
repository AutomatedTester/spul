import { screen, within } from '@testing-library/vue'
import { http, HttpResponse } from 'msw'
import { expect, it } from 'vitest'
import { api, server } from './api'
import { open } from './open'

it('says when there are none', async () => {
  await open('/orders')
  expect(await screen.findByText('You have not ordered anything yet.')).toBeVisible()
})

it('lists the newest first', async () => {
  api.pay(api.cart({ MUG: 1 }))
  api.pay(api.cart({ 'BEANS-250': 1 }))
  await open('/orders')
  const links = await screen.findAllByRole('link', { name: /^Order \d+$/ })
  expect(links.map((link) => link.textContent)).toEqual(['Order 1002', 'Order 1001'])
  expect(screen.getByText('£10.20')).toBeVisible()
})

it('opens one from its address, without thanking for it again', async () => {
  const delivery = {
    name: 'Sam Taylor',
    address: '12 Candlemaker Row',
    town: 'Edinburgh',
    postcode: 'EH1 2QE',
  }
  api.pay(api.cart({ MUG: 2 }), delivery)
  await open('/orders/1001')
  expect(await screen.findByRole('heading', { name: 'Order 1001' })).toBeVisible()
  expect(document.title).toBe('Order 1001 · Fieldcup Coffee')
  const items = within(screen.getByRole('list', { name: 'Items' }))
  expect(items.getByText('2 × £12.00')).toBeVisible()
  expect(screen.getByText(/12 Candlemaker Row/)).toBeVisible()
  expect(screen.queryByRole('status')).not.toBeInTheDocument()
})

it.each(['/orders/1001', '/orders/latest'])('does not find %s', async (path) => {
  await open(path)
  expect(await screen.findByRole('heading', { name: 'Page not found' })).toBeVisible()
})

it('can be tried again when the shop cannot be reached', async () => {
  api.pay(api.cart({ MUG: 1 }))
  server.use(http.get('/api/orders', () => new HttpResponse(null, { status: 502 }), { once: true }))
  const { user } = await open('/orders')
  await user.click(await screen.findByRole('button', { name: 'Try again' }))
  expect(await screen.findByRole('link', { name: 'Order 1001' })).toBeVisible()
})
