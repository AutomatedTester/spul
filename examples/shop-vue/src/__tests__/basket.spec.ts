import { screen } from '@testing-library/vue'
import { http, HttpResponse } from 'msw'
import { expect, it } from 'vitest'
import { api, server } from './api'
import { open } from './open'

const row = (name: string) => screen.findByRole('row', { name })

it('is empty to begin with', async () => {
  await open('/basket')
  expect(await screen.findByText('Your basket is empty.')).toBeVisible()
  expect(screen.queryByRole('link', { name: 'Check out' })).not.toBeInTheDocument()
})

it('is as an earlier visit left it, with VAT added', async () => {
  api.cart({ MUG: 2, 'BEANS-250': 1 })
  await open('/basket')
  expect(await row('Subtotal £32.50')).toBeVisible()
  expect(await row('VAT £6.50')).toBeVisible()
  expect(await row('Total £39.00')).toBeVisible()
})

it('is kept when the page is closed and opened again', async () => {
  const first = await open('/products/enamel-mug')
  await first.user.click(await screen.findByRole('button', { name: 'Add to basket' }))
  await screen.findByText('Added 1 × Enamel mug to your basket.')
  first.unmount()
  await open('/basket')
  expect(await screen.findByText('1 × £12.00')).toBeVisible()
})

it('is loading, not empty, while its first thing is on the way', async () => {
  const made = Promise.withResolvers<void>()
  server.use(http.post('/api/carts', async () => void (await made.promise)))
  const { user } = await open('/products/enamel-mug')
  await user.click(await screen.findByRole('button', { name: 'Add to basket' }))
  await user.click(screen.getByRole('link', { name: 'Basket' }))
  expect(await screen.findByRole('heading', { name: 'Basket' })).toBeVisible()
  expect(screen.getByText('Loading…')).toBeInTheDocument()
  expect(screen.queryByText('Your basket is empty.')).not.toBeInTheDocument()
  made.resolve()
  expect(await screen.findByText('1 × £12.00')).toBeVisible()
})

it('is not lost to a late answer about the one before it', async () => {
  api.cart({ MUG: 1 })
  api.forgetCarts()
  const asked = Promise.withResolvers<void>()
  const answer = Promise.withResolvers<void>()
  server.use(
    http.get(
      '/api/carts/:id',
      async () => {
        asked.resolve()
        await answer.promise
        return HttpResponse.json({ error: 'unknown_cart' }, { status: 404 })
      },
      { once: true },
    ),
  )
  const { user } = await open('/products/enamel-mug')
  await asked.promise
  await user.click(await screen.findByRole('button', { name: 'Add to basket' }))
  await screen.findByText('Added 1 × Enamel mug to your basket.')
  answer.resolve()
  await user.click(screen.getByRole('link', { name: 'Basket' }))
  expect(await screen.findByText('1 × £12.00')).toBeVisible()
})

it('says which order it became when another tab has paid for it', async () => {
  const id = api.cart({ MUG: 1 })
  const { user } = await open('/basket')
  const more = await screen.findByRole('button', { name: 'One more' })
  api.pay(id)
  await user.click(more)
  expect(await screen.findByText('Your basket is empty.')).toBeVisible()
  await user.click(screen.getByRole('link', { name: 'Order 1001' }))
  expect(await screen.findByRole('heading', { name: 'Order 1001' })).toBeVisible()
})

it('is empty when the shop has forgotten it', async () => {
  api.cart({ MUG: 2 })
  api.forgetCarts()
  await open('/basket')
  expect(await screen.findByText('Your basket is empty.')).toBeVisible()
  expect(localStorage.getItem('fieldcup:cart')).toBeFalsy()
})

it('adds up quick taps', async () => {
  api.cart({ MUG: 1 })
  const { user } = await open('/basket')
  const more = await screen.findByRole('button', { name: 'One more' })
  await Promise.all([user.click(more), user.click(more), user.click(more)])
  expect(await screen.findByText('4 × £12.00')).toBeVisible()
})

it('loses a line at one fewer than one, and at Remove', async () => {
  api.cart({ MUG: 1, 'BEANS-250': 3 })
  const { user } = await open('/basket')
  await user.click((await screen.findAllByRole('button', { name: 'One fewer' }))[0]!)
  await expect.poll(() => screen.queryByRole('group', { name: 'Enamel mug' })).toBeNull()
  await user.click(screen.getByRole('button', { name: 'Remove' }))
  expect(await screen.findByText('Your basket is empty.')).toBeVisible()
})

it('takes a code whatever its case, until it is removed', async () => {
  api.cart({ MUG: 2, 'BEANS-250': 1 })
  const { user } = await open('/basket')
  await user.type(await screen.findByRole('textbox', { name: 'Discount code' }), ' welcome10 ')
  await user.click(screen.getByRole('button', { name: 'Apply' }))
  expect(await screen.findByText('WELCOME10 applied.')).toBeVisible()
  expect(await row('Discount WELCOME10 (10%) −£3.25')).toBeVisible()
  await user.click(screen.getByRole('button', { name: 'Remove WELCOME10' }))
  expect(await screen.findByRole('textbox', { name: 'Discount code' })).toHaveValue('')
  expect(await row('Total £39.00')).toBeVisible()
})

it.each([
  ['', 'Enter a discount code.'],
  ['nope', 'NOPE is not a discount code.'],
  ['BULK', 'BULK needs a subtotal of £50.00 or more.'],
])('says why the code “%s” does not apply', async (code, reason) => {
  api.cart({ MUG: 1 })
  const { user } = await open('/basket')
  const box = await screen.findByRole('textbox', { name: 'Discount code' })
  if (code) await user.type(box, code)
  await user.click(screen.getByRole('button', { name: 'Apply' }))
  expect(await screen.findByText(reason)).toBeVisible()
  expect(box).toHaveAccessibleDescription(reason)
})

it('says when a code it has stops applying', async () => {
  api.cart({ MUG: 1 }, 'BULK')
  await open('/basket')
  expect(await screen.findByText('BULK needs a subtotal of £50.00 or more.')).toBeVisible()
  expect(screen.getByRole('button', { name: 'Remove BULK' })).toBeVisible()
  expect(screen.queryByText('BULK applied.')).not.toBeInTheDocument()
})

it('keeps what it had when a change cannot be made', async () => {
  api.cart({ MUG: 1 })
  server.use(http.put('/api/carts/:id/items/:sku', () => HttpResponse.error(), { once: true }))
  const { user } = await open('/basket')
  await user.click(await screen.findByRole('button', { name: 'Remove' }))
  expect(await screen.findByRole('alert')).toHaveTextContent('Something went wrong.')
  expect(screen.getByText('1 × £12.00')).toBeVisible()
  await user.click(screen.getByRole('button', { name: 'One more' }))
  expect(await screen.findByText('2 × £12.00')).toBeVisible()
  expect(screen.queryByRole('alert')).not.toBeInTheDocument()
})
