import { screen, within } from '@testing-library/react'
import { delay, http, HttpResponse } from 'msw'
import { beforeEach, expect, test } from 'vitest'
import { openShop } from '../test/openShop'
import { server, shop } from '../test/server'

beforeEach(() => {
  shop.baskets = [{ id: 1, code: null, lines: new Map([['MUG', 2], ['BEANS-250', 1]]) }]
  localStorage.setItem('basket', '1')
})

const line = (name: string) => screen.findByRole('group', { name })
const total = (name: string) => screen.findByRole('row', { name })

test('a basket is still there when the shop is opened again', async () => {
  localStorage.clear()
  const first = openShop('/products/enamel-mug')
  await screen.findByRole('spinbutton')
  await first.user.click(screen.getByRole('button', { name: 'Add to basket' }))
  await screen.findByText('Added 1 × Enamel mug to your basket.')
  first.close()

  openShop('/basket')
  expect(within(await line('Enamel mug')).getByText('1 × £12.00')).toBeVisible()
})

test('each change to a quantity is priced again', async () => {
  const { user } = openShop('/basket')
  expect(await total('Total £39.00')).toBeVisible()
  await user.click(within(await line('House blend beans, 250 g')).getByRole('button', { name: 'One more' }))
  expect(await total('Total £49.20')).toBeVisible()
  await user.click(within(await line('Enamel mug')).getByRole('button', { name: 'One fewer' }))
  expect(await total('Total £34.80')).toBeVisible()
})

test('one fewer than one, or Remove, takes a line away', async () => {
  const { user } = openShop('/basket')
  await user.click(within(await line('House blend beans, 250 g')).getByRole('button', { name: 'One fewer' }))
  await expect.poll(() => screen.queryByRole('group', { name: /beans/ })).toBeNull()
  await user.click(within(await line('Enamel mug')).getByRole('button', { name: 'Remove' }))
  expect(await screen.findByText('Your basket is empty.')).toBeVisible()
})

test('a code is applied in any case, and removed', async () => {
  const { user } = openShop('/basket')
  await user.type(await screen.findByRole('textbox', { name: 'Discount code' }), 'welcome10{Enter}')
  expect(await screen.findByText('WELCOME10 applied.')).toBeVisible()
  expect(await total('Discount WELCOME10 (10%) −£3.25')).toBeVisible()
  expect(screen.queryByRole('textbox')).toBeNull()
  await user.click(screen.getByRole('button', { name: 'Remove WELCOME10' }))
  expect(await screen.findByRole('textbox', { name: 'Discount code' })).toBeVisible()
  expect(await total('Total £39.00')).toBeVisible()
})

test.each([
  ['NOPE', 'NOPE is not a discount code.'],
  ['bulk', 'BULK needs a subtotal of £50.00 or more.'],
  ['', 'Enter a discount code.'],
])('the code "%s" is refused beside its field', async (code, message) => {
  const { user } = openShop('/basket')
  await user.type(await screen.findByRole('textbox', { name: 'Discount code' }), `${code}{Enter}`)
  expect(await screen.findByText(message)).toBeVisible()
  expect(screen.getByRole('textbox')).toHaveAccessibleDescription(message)
})

test('a code that the basket no longer reaches says why it takes nothing off', async () => {
  server.use(
    http.get('/api/carts/1', () =>
      HttpResponse.json({
        cart: {
          id: 1,
          code: 'BULK',
          code_refused: { error: 'code_needs_more', code: 'BULK', min_subtotal_cents: 5000 },
          quote: {
            lines: [{ sku: 'MUG', name: 'Enamel mug', quantity: 1, unit_cents: 1200, line_cents: 1200 }],
            subtotal_cents: 1200,
            discount: null,
            tax_cents: 240,
            total_cents: 1440,
          },
        },
      }),
    ),
  )
  openShop('/basket')
  expect(await screen.findByText('BULK needs a subtotal of £50.00 or more.')).toBeVisible()
  expect(screen.getByRole('button', { name: 'Remove BULK' })).toBeVisible()
  expect(screen.queryByText('BULK applied.')).toBeNull()
})

test('a new quantity is shown before the shop has answered', async () => {
  server.use(
    http.put('/api/carts/:id/items/:sku', async () => {
      await delay('infinite')
    }),
  )
  const { user } = openShop('/basket')
  await user.click(within(await line('Enamel mug')).getByRole('button', { name: 'One more' }))
  const mug = within(await line('Enamel mug'))
  expect(await mug.findByText('3 × £12.00')).toBeVisible()
  expect(mug.getByText('£36.00')).toBeVisible()
  expect(within(await line('House blend beans, 250 g')).getByText('1 × £8.50')).toBeVisible()
})

test('a change that is refused is undone, and says so', async () => {
  let refuse = () => {}
  server.use(
    http.put('/api/carts/:id/items/:sku', async () => {
      await new Promise<void>((resolve) => (refuse = resolve))
      return HttpResponse.json({ error: 'pricing_unavailable' }, { status: 502 })
    }),
  )
  const { user } = openShop('/basket')
  await user.click(within(await line('Enamel mug')).getByRole('button', { name: 'One fewer' }))
  expect(await screen.findByText('1 × £12.00')).toBeVisible()
  expect(screen.queryByRole('alert')).toBeNull()
  refuse()
  expect(await screen.findByRole('alert')).toHaveTextContent('Something went wrong. Try again in a moment.')
  expect(within(await line('Enamel mug')).getByText('2 × £12.00')).toBeVisible()
})

test('a change that was made, though its answer was a failure, is shown', async () => {
  server.use(
    http.put('/api/carts/:id/items/:sku', () => {
      // The API saves the change, then cannot price the basket.
      shop.baskets[0]!.lines.set('MUG', 3)
      return HttpResponse.json({ error: 'pricing_unavailable' }, { status: 502 })
    }),
  )
  const { user } = openShop('/basket')
  await user.click(within(await line('Enamel mug')).getByRole('button', { name: 'One more' }))
  expect(await screen.findByRole('alert')).toHaveTextContent('Something went wrong. Try again in a moment.')
  expect(await total('Total £53.40')).toBeVisible()
  expect(within(await line('Enamel mug')).getByText('3 × £12.00')).toBeVisible()
})

test('a change that fails leaves the basket as it was, and says so', async () => {
  server.use(http.put('/api/carts/:id/items/:sku', () => HttpResponse.error()))
  const { user } = openShop('/basket')
  await user.click(within(await line('Enamel mug')).getByRole('button', { name: 'One more' }))
  expect(await screen.findByRole('alert')).toHaveTextContent('Something went wrong. Try again in a moment.')
  expect(within(await line('Enamel mug')).getByText('2 × £12.00')).toBeVisible()
})

test('a basket that was paid for in another tab is over', async () => {
  const { user } = openShop('/basket')
  const more = within(await line('Enamel mug')).getByRole('button', { name: 'One more' })
  shop.baskets[0]!.order = 1001
  await user.click(more)
  expect(await screen.findByText('Your basket is empty.')).toBeVisible()
})

test('a basket the shop has lost is an empty one', async () => {
  shop.baskets = []
  openShop('/basket')
  expect(await screen.findByText('Your basket is empty.')).toBeVisible()
  expect(localStorage.getItem('basket')).toBeNull()
})

test('whatever fails, it is said once, and not of the code', async () => {
  server.use(
    http.put('/api/carts/:id/items/:sku', () => HttpResponse.error()),
    http.put('/api/carts/:id/code', () => HttpResponse.error()),
  )
  const { user } = openShop('/basket')
  await user.click(within(await line('Enamel mug')).getByRole('button', { name: 'One more' }))
  await screen.findByRole('alert')
  await user.type(screen.getByRole('textbox'), 'WELCOME10{Enter}')
  await expect.poll(() => screen.getByRole('button', { name: 'Apply' }).getAttribute('aria-disabled')).toBeNull()
  expect(screen.getAllByText('Something went wrong. Try again in a moment.')).toHaveLength(1)
  expect(screen.getByRole('textbox')).toBeValid()
})

test('the keyboard can go on from where it was', async () => {
  const { user } = openShop('/basket')
  const more = within(await line('Enamel mug')).getByRole('button', { name: 'One more' })
  more.focus()
  await user.keyboard('{Enter}')
  expect(await screen.findByText('3 × £12.00')).toBeVisible()
  expect(more).toHaveFocus()
  await user.type(screen.getByRole('textbox'), 'NOPE')
  await user.click(screen.getByRole('button', { name: 'Apply' }))
  await screen.findByText('NOPE is not a discount code.')
  expect(screen.getByRole('textbox')).toHaveFocus()
})
