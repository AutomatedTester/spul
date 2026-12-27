import type { UserEvent } from '@testing-library/user-event'
import { screen } from '@testing-library/vue'
import { http, HttpResponse } from 'msw'
import { expect, it } from 'vitest'
import { api, server } from './api'
import { open } from './open'

const VISA = 'Visa ending 4242, expires 12/2030'

async function fillIn(user: UserEvent, card = VISA) {
  await user.type(await screen.findByRole('textbox', { name: 'Full name' }), 'Sam Taylor')
  await user.type(screen.getByRole('textbox', { name: 'Address' }), '12 Candlemaker Row')
  await user.type(screen.getByRole('textbox', { name: 'Town or city' }), 'Edinburgh')
  await user.type(screen.getByRole('textbox', { name: 'Postcode' }), 'eh1 2qe')
  await user.click(screen.getByRole('radio', { name: card }))
}

it('has nothing to pay for with an empty basket', async () => {
  await open('/checkout')
  expect(await screen.findByText('Your basket is empty.')).toBeVisible()
  expect(screen.queryByRole('button', { name: /^Pay/ })).not.toBeInTheDocument()
})

it('names each thing that is missing, and forgets each as it is put right', async () => {
  api.cart({ 'BEANS-250': 1 })
  const { user } = await open('/checkout')
  await user.click(await screen.findByRole('button', { name: 'Pay £10.20' }))
  const name = screen.getByRole('textbox', { name: 'Full name' })
  await expect.poll(() => document.activeElement).toBe(name)
  expect(name).toHaveAccessibleDescription('Enter your full name.')
  for (const problem of [
    'Enter your address.',
    'Enter your town or city.',
    'Enter your postcode.',
    'Choose a card.',
  ]) {
    expect(screen.getByText(problem)).toBeVisible()
  }
  await user.type(name, 'Sam Taylor')
  await expect.poll(() => screen.queryByText('Enter your full name.')).toBeNull()
  expect(name).toBeValid()
  expect(api.orders).toHaveLength(0)
})

it('pays once, confirms the order once, and empties the basket', async () => {
  api.cart({ 'BEANS-250': 1 })
  const { router, user } = await open('/checkout')
  await fillIn(user)
  let payments = 0
  server.events.on('request:start', ({ request }) => {
    if (request.url.endsWith('/checkout')) payments += 1
  })
  await user.dblClick(screen.getByRole('button', { name: 'Pay £10.20' }))
  expect(await screen.findByRole('heading', { name: 'Order 1001' })).toBeVisible()
  expect(screen.getByText('Thank you. Your order is confirmed.')).toBeVisible()
  expect(screen.getByText('Paid £10.20 with Visa ending 4242.')).toBeVisible()
  expect(screen.getByText('A receipt is on its way to sam@example.com.')).toBeVisible()
  expect(screen.getByText('Placed on 1 January 2026.')).toBeVisible()
  expect(payments).toBe(1)
  expect(api.orders[0]!.delivery).toEqual({
    name: 'Sam Taylor',
    address: '12 Candlemaker Row',
    town: 'Edinburgh',
    postcode: 'EH1 2QE',
  })

  api.receiptsSent()
  await user.click(screen.getByRole('link', { name: 'Orders' }))
  expect(await screen.findByText('1 January 2026')).toBeVisible()
  await user.click(await screen.findByRole('link', { name: 'Order 1001' }))
  expect(await screen.findByText('A receipt was sent to sam@example.com.')).toBeVisible()
  expect(screen.queryByText('Thank you. Your order is confirmed.')).not.toBeInTheDocument()

  await router.push('/basket')
  expect(await screen.findByText('Your basket is empty.')).toBeVisible()
})

it('goes to the order when another tab has already paid', async () => {
  const id = api.cart({ 'BEANS-250': 1 })
  const { user } = await open('/checkout')
  await fillIn(user)
  api.pay(id)
  await user.click(screen.getByRole('button', { name: 'Pay £10.20' }))
  expect(await screen.findByRole('heading', { name: 'Order 1001' })).toBeVisible()
  expect(api.orders).toHaveLength(1)
})

it('says when a card has expired, and takes another', async () => {
  api.cart({ MUG: 1 })
  const { user } = await open('/checkout')
  await fillIn(user, 'Visa ending 0005, expired 11/2025')
  await user.click(screen.getByRole('button', { name: 'Pay £14.40' }))
  expect(await screen.findByRole('alert')).toHaveTextContent(
    'Your Visa ending 0005 expired in 11/2025. Choose another card.',
  )
  expect(screen.getByRole('button', { name: 'Pay £14.40' })).toHaveFocus()
  await user.click(screen.getByRole('radio', { name: VISA }))
  await user.click(screen.getByRole('button', { name: 'Pay £14.40' }))
  expect(await screen.findByText('Paid £14.40 with Visa ending 4242.')).toBeVisible()
})

it('shows what the API finds wrong with an address', async () => {
  api.cart({ MUG: 1 })
  server.use(
    http.post('/api/carts/:id/checkout', () =>
      HttpResponse.json({ error: 'bad_delivery', fields: ['postcode'] }, { status: 422 }),
    ),
  )
  const { user } = await open('/checkout')
  await fillIn(user)
  await user.click(screen.getByRole('button', { name: 'Pay £14.40' }))
  expect(await screen.findByText('Enter a full UK postcode, such as EH1 1YZ.')).toBeVisible()
  expect(screen.getByRole('textbox', { name: 'Postcode' })).toBeInvalid()
})

it('keeps what was typed when the payment does not get through', async () => {
  api.cart({ MUG: 1 })
  server.use(http.post('/api/carts/:id/checkout', () => HttpResponse.error(), { once: true }))
  const { user } = await open('/checkout')
  await fillIn(user)
  await user.click(screen.getByRole('button', { name: 'Pay £14.40' }))
  expect(await screen.findByRole('alert')).toHaveTextContent('Something went wrong.')
  expect(screen.getByRole('textbox', { name: 'Full name' })).toHaveValue('Sam Taylor')
  await user.click(screen.getByRole('button', { name: 'Pay £14.40' }))
  expect(await screen.findByRole('heading', { name: 'Order 1001' })).toBeVisible()
})

it('leaves someone who has gone elsewhere where they are', async () => {
  const id = api.cart({ MUG: 1 })
  const answer = Promise.withResolvers<void>()
  server.use(
    http.post('/api/carts/:id/checkout', async () => {
      await answer.promise
      return HttpResponse.json({ order: api.pay(id) }, { status: 201 })
    }),
  )
  const { router, user } = await open('/checkout')
  await fillIn(user)
  await user.click(screen.getByRole('button', { name: 'Pay £14.40' }))
  await user.click(screen.getByRole('link', { name: 'Catalogue' }))
  await screen.findByRole('list', { name: 'Products' })
  answer.resolve()
  await expect.poll(() => localStorage.getItem('fieldcup:cart')).toBeFalsy()
  expect(router.currentRoute.value.path).toBe('/')
  await user.click(screen.getByRole('link', { name: 'Orders' }))
  await user.click(await screen.findByRole('link', { name: 'Order 1001' }))
  expect(await screen.findByText('Thank you. Your order is confirmed.')).toBeVisible()
})

it('keeps the form when the cards cannot be read again', async () => {
  api.cart({ MUG: 1 })
  const { queries, user } = await open('/checkout')
  await fillIn(user)
  server.use(http.get('/api/cards', () => HttpResponse.error()))
  await queries.invalidateQueries({ key: ['cards'] })
  expect(screen.getByRole('textbox', { name: 'Full name' })).toHaveValue('Sam Taylor')
  expect(screen.queryByRole('alert')).not.toBeInTheDocument()
})
