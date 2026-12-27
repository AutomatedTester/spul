import { screen, within } from '@testing-library/react'
import { http, HttpResponse } from 'msw'
import { expect, test } from 'vitest'
import { openShop } from '../test/openShop'
import { server, shop } from '../test/server'

const add = () => screen.getByRole('button', { name: 'Add to basket' })

test('adds the quantity to a new basket, and the menu counts it', async () => {
  const { user } = openShop('/products/enamel-mug')
  const quantity = await screen.findByRole('spinbutton', { name: 'Quantity' })
  await user.clear(quantity)
  await user.type(quantity, '2')
  await user.click(add())
  expect(await screen.findByText('Added 2 × Enamel mug to your basket.')).toBeVisible()
  // The count is for the eye: the link is still called Basket.
  expect(within(screen.getByRole('link', { name: 'Basket' })).getByText('2')).toBeVisible()
  await user.click(add())
  await expect.poll(() => shop.baskets[0]?.lines.get('MUG')).toBe(4)
  expect(shop.baskets).toHaveLength(1)
})

test.each(['', '0', '100', '1.5'])('a quantity of "%s" is not one', async (typed) => {
  const { user } = openShop('/products/enamel-mug')
  const quantity = await screen.findByRole('spinbutton', { name: 'Quantity' })
  await user.clear(quantity)
  if (typed) await user.type(quantity, typed)
  await user.click(add())
  expect(await screen.findByText('Enter a quantity from 1 to 99.')).toBeVisible()
  expect(quantity).toBeInvalid()
  expect(shop.baskets).toHaveLength(0)
})

test('a line that would pass 99 is refused, and says why', async () => {
  shop.baskets = [{ id: 1, code: null, lines: new Map([['MUG', 99]]) }]
  localStorage.setItem('basket', '1')
  const { user } = openShop('/products/enamel-mug')
  await screen.findByRole('spinbutton')
  await user.click(add())
  expect(await screen.findByRole('alert')).toHaveTextContent('A basket holds up to 99 of each product.')
})

test.each([
  ['paid for', () => (shop.baskets = [{ id: 1, code: null, lines: new Map([['BEANS-250', 1]]), order: 1001 }])],
  ['lost', () => (shop.baskets = [{ id: 7, code: null, lines: new Map() }])],
])('a basket that was %s is followed by a new one', async (_, given) => {
  given()
  localStorage.setItem('basket', '1')
  const { user } = openShop('/products/enamel-mug')
  await screen.findByRole('spinbutton')
  await user.click(add())
  expect(await screen.findByText('Added 1 × Enamel mug to your basket.')).toBeVisible()
  expect(shop.baskets).toHaveLength(2)
  expect(localStorage.getItem('basket')).toBe('2')
  expect(shop.baskets[1]!.lines).toEqual(new Map([['MUG', 1]]))
})

test('adding that fails says so', async () => {
  server.use(http.post('/api/carts', () => HttpResponse.json({ error: 'pricing_unavailable' }, { status: 502 })))
  const { user } = openShop('/products/enamel-mug')
  await screen.findByRole('spinbutton')
  await user.click(add())
  expect(await screen.findByRole('alert')).toHaveTextContent('Something went wrong. Try again in a moment.')
})

test('a product that does not exist is a page that is not found', async () => {
  const { user } = openShop('/products/teapot')
  expect(await screen.findByRole('heading', { name: 'Page not found' })).toBeVisible()
  await user.click(screen.getByRole('link', { name: 'Go to the catalogue' }))
  expect(await screen.findByRole('heading', { name: 'Catalogue' })).toBeVisible()
})

test('a page that cannot be loaded has a title, and can be tried again', async () => {
  let down = true
  server.use(http.get('/api/products/:slug', () => (down ? HttpResponse.error() : undefined)))
  const { user } = openShop('/products/enamel-mug')
  expect(await screen.findByRole('alert')).toBeVisible()
  expect(screen.getByRole('heading', { level: 1 })).toBeVisible()
  down = false
  await user.click(screen.getByRole('button', { name: 'Try again' }))
  expect(await screen.findByRole('heading', { name: 'Enamel mug' })).toBeVisible()
})
