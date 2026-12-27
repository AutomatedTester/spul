import { screen } from '@testing-library/react'
import { beforeEach, expect, test } from 'vitest'
import type { Order } from '../api/types'
import { openShop } from '../test/openShop'
import { shop } from '../test/server'

const order = (number: number, status: Order['email']['status'] = 'queued'): Order => ({
  number,
  placed_at: '2026-01-01T09:00:00.000Z',
  lines: [{ sku: 'MUG', name: 'Enamel mug', quantity: 2, unit_cents: 1200, line_cents: 2400 }],
  subtotal_cents: 2400,
  discount: null,
  tax_cents: 480,
  total_cents: 2880,
  card: { brand: 'Visa', last4: '4242' },
  delivery: null,
  email: { to: 'sam@example.com', status },
})

beforeEach(() => {
  shop.orders = [order(1002), order(1001, 'sent')]
})

test('orders are listed as they come, and each opens', async () => {
  const { user } = openShop('/orders')
  await screen.findByRole('link', { name: 'Order 1002' })
  expect(screen.getAllByRole('link', { name: /^Order / }).map((link) => link.textContent)).toEqual([
    'Order 1002',
    'Order 1001',
  ])
  await user.click(screen.getByRole('link', { name: 'Order 1001' }))
  expect(await screen.findByText('A receipt was sent to sam@example.com.')).toBeVisible()
  expect(screen.getByText('Placed on 1 January 2026.')).toBeVisible()
  expect(screen.getByText('2 × Enamel mug')).toBeVisible()
})

test('no orders yet', async () => {
  shop.orders = []
  openShop('/orders')
  expect(await screen.findByText('You have not ordered anything yet.')).toBeVisible()
})

test('an order is confirmed the first time it is shown, and not when it is loaded again', async () => {
  const { router, close } = openShop('/orders/1002', { state: { justPlaced: true } })
  expect(await screen.findByRole('status')).toHaveTextContent('Thank you. Your order is confirmed.')
  expect(screen.getByText('A receipt is on its way to sam@example.com.')).toBeVisible()
  await expect.poll(() => router.state.location.state).toBeNull()
  close()
  openShop('/orders/1002', { state: router.state.location.state })
  expect(await screen.findByRole('heading', { name: 'Order 1002' })).toBeVisible()
  expect(screen.queryByRole('status')).toBeNull()
})

test.each(['/orders/9999', '/orders/mug', '/no-such-page'])('%s is not found', async (path) => {
  openShop(path)
  expect(await screen.findByRole('heading', { name: 'Page not found' })).toBeVisible()
})
