import { screen } from '@testing-library/react'
import type { UserEvent } from '@testing-library/user-event'
import { http, HttpResponse } from 'msw'
import { beforeEach, expect, test } from 'vitest'
import { goOnline, inAnotherTab, openShop } from '../test/openShop'
import { server, shop } from '../test/server'

beforeEach(() => {
  shop.baskets = [{ id: 1, code: null, lines: new Map([['BEANS-250', 1]]) }]
  localStorage.setItem('basket', '1')
})

const field = (name: string) => screen.getByRole('textbox', { name })
const pay = () => screen.findByRole('button', { name: 'Pay £10.20' })

async function fillIn(user: UserEvent, card = 'Visa ending 4242, expires 12/2030') {
  await pay()
  await user.type(field('Full name'), 'Sam Taylor')
  await user.type(field('Address'), '12 Candlemaker Row')
  await user.type(field('Town or city'), 'Edinburgh')
  await user.type(field('Postcode'), 'eh1 2qe')
  await user.click(screen.getByRole('radio', { name: card }))
}

test('says everything that is missing at once, each beside its field', async () => {
  const { user } = openShop('/checkout')
  await user.click(await pay())
  expect(await screen.findByText('Choose a card.')).toBeVisible()
  for (const [name, message] of [
    ['Full name', 'Enter your full name.'],
    ['Address', 'Enter your address.'],
    ['Town or city', 'Enter your town or city.'],
    ['Postcode', 'Enter your postcode.'],
  ] as const) {
    expect(field(name)).toBeInvalid()
    expect(field(name)).toHaveAccessibleDescription(message)
  }
  expect(field('Full name')).toHaveFocus()
})

test('a postcode has to be a whole one', async () => {
  const { user } = openShop('/checkout')
  await pay()
  await user.type(field('Postcode'), 'EH1')
  await user.click(await pay())
  expect(await screen.findByText('Enter a full UK postcode, such as EH1 1YZ.')).toBeVisible()
  await user.type(field('Postcode'), ' 1YZ')
  expect(field('Postcode')).toBeValid()
})

test('paying leads to the order, and ends the basket', async () => {
  const { user, router } = openShop('/checkout')
  await fillIn(user)
  await user.click(await pay())
  expect(await screen.findByRole('heading', { name: 'Order 1001' })).toBeVisible()
  expect(screen.getByRole('status')).toHaveTextContent('Thank you. Your order is confirmed.')
  expect(screen.getByText('Paid £10.20 with Visa ending 4242.')).toBeVisible()
  expect(localStorage.getItem('basket')).toBeNull()
  expect(router.state.location.pathname).toBe('/orders/1001')
  expect(shop.orders[0]!.delivery!.town).toBe('Edinburgh')
})

test('a card that has expired is declined, and what was typed stays', async () => {
  const { user } = openShop('/checkout')
  await fillIn(user, 'Visa ending 0005, expired 11/2025')
  await user.click(await pay())
  expect(await screen.findByRole('alert')).toHaveTextContent(
    'Your Visa ending 0005 expired in 11/2025. Choose another card.',
  )
  expect(field('Address')).toHaveValue('12 Candlemaker Row')
  await user.click(screen.getByRole('radio', { name: /4242/ }))
  await user.click(await pay())
  expect(await screen.findByRole('heading', { name: 'Order 1001' })).toBeVisible()
})

test('a basket that another tab has paid for leads to its order, and is not paid for twice', async () => {
  const { user } = openShop('/checkout')
  await fillIn(user)
  const { quote } = await fetch('/api/carts/1').then(async (reply) => (await reply.json()).cart)
  shop.baskets[0]!.order = 1001
  shop.orders = [
    {
      number: 1001,
      placed_at: '2026-01-01T09:00:00.000Z',
      ...quote,
      card: { brand: 'Visa', last4: '4242' },
      delivery: null,
      email: { to: 'sam@example.com', status: 'sent' },
    },
  ]
  await user.click(await pay())
  expect(await screen.findByRole('heading', { name: 'Order 1001' })).toBeVisible()
  expect(shop.orders).toHaveLength(1)
})

test('a payment that fails says so, and can be tried again', async () => {
  server.use(http.post('/api/carts/:id/checkout', () => HttpResponse.error(), { once: true }))
  const { user } = openShop('/checkout')
  await fillIn(user)
  await user.click(await pay())
  expect(await screen.findByRole('alert')).toHaveTextContent('Something went wrong. Try again in a moment.')
  await user.click(await pay())
  expect(await screen.findByRole('heading', { name: 'Order 1001' })).toBeVisible()
})

test('an empty basket cannot be paid for', async () => {
  localStorage.clear()
  openShop('/checkout')
  expect(await screen.findByText('Your basket is empty.')).toBeVisible()
  expect(screen.queryByRole('button', { name: /Pay/ })).toBeNull()
})

/** Holds the payment's answer back until it is let go. */
function holdPayment() {
  let letGo = () => {}
  const held = new Promise<void>((resolve) => (letGo = resolve))
  server.use(
    http.post('/api/carts/:id/checkout', async () => {
      await held
    }),
  )
  return { letGo }
}

test('leaving while the payment is on its way still ends the basket', async () => {
  const payment = holdPayment()
  const { user, router } = openShop('/checkout')
  await fillIn(user)
  await user.click(await pay())
  await user.click(screen.getByRole('link', { name: 'Basket' }))
  await screen.findByRole('group', { name: 'House blend beans, 250 g' })
  payment.letGo()
  expect(await screen.findByText('Your basket is empty.')).toBeVisible()
  expect(router.state.location.pathname).toBe('/basket')
  expect(shop.orders).toHaveLength(1)
})

test('two tabs that pay at once both come to the order', async () => {
  const payment = holdPayment()
  const { user } = openShop('/checkout')
  await fillIn(user)
  await user.click(await pay())
  inAnotherTab(() => localStorage.removeItem('basket'))
  expect(await pay()).toBeVisible()
  payment.letGo()
  expect(await screen.findByRole('heading', { name: 'Order 1001' })).toBeVisible()
})

test('pressing Pay twice pays once', async () => {
  const { user } = openShop('/checkout')
  await fillIn(user)
  await user.dblClick(await pay())
  expect(await screen.findByRole('heading', { name: 'Order 1001' })).toBeVisible()
  expect(shop.orders).toHaveLength(1)
})

test('going back from the order does not lead to paying again', async () => {
  const { user, router } = openShop('/basket')
  await user.click(await screen.findByRole('link', { name: 'Check out' }))
  await fillIn(user)
  await user.click(await pay())
  await screen.findByRole('heading', { name: 'Order 1001' })
  await router.navigate(-1)
  expect(await screen.findByRole('heading', { name: 'Basket' })).toBeVisible()
  expect(await screen.findByText('Your basket is empty.')).toBeVisible()
})

test('a payment without a network fails, and is not sent later by itself', async () => {
  const { user } = openShop('/checkout')
  await fillIn(user)
  goOnline(false)
  server.use(http.post('/api/carts/:id/checkout', () => HttpResponse.error(), { once: true }))
  await user.click(await pay())
  expect(await screen.findByRole('alert')).toBeVisible()
  goOnline(true)
  await user.click(screen.getByRole('link', { name: 'Orders' }))
  expect(await screen.findByText('You have not ordered anything yet.')).toBeVisible()
})

test('a basket that another tab has emptied is shown as it is', async () => {
  const { user } = openShop('/checkout')
  await fillIn(user)
  server.use(http.post('/api/carts/:id/checkout', () => HttpResponse.json({ error: 'cart_empty' }, { status: 409 })))
  shop.baskets[0]!.lines.clear()
  await user.click(await pay())
  expect(await screen.findByText('Your basket is empty.')).toBeVisible()
})
