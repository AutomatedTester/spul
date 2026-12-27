import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { addToBasket, readBasket } from '../../server/services/basket'
import { getOrder, hasExpired, listCards, listOrders, placeOrder } from '../../server/services/orders'
import { sendReceipt } from '../../server/services/receipts'
import type { Db } from '../../server/services/types'
import { createDb } from './db'

const NOW = new Date('2026-01-01T09:00:00Z')
const VISA = 1
const EXPIRED = 3
const checkout = { name: 'Sam Taylor', address: '12 Candlemaker Row', town: 'Edinburgh', postcode: 'EH1 2QE', cardId: VISA, totalCents: 1020 }

let db: Db
let close: () => Promise<void>
let basket: string
const queueReceipt = vi.fn(async () => {})

beforeEach(async () => {
  queueReceipt.mockReset()
  ;({ db, close } = await createDb())
  ;({ id: basket } = await addToBasket(db, undefined, { sku: 'BEANS-250', quantity: 1 }, NOW))
})
afterEach(() => close())

it('takes a card until the end of its month', () => {
  const card = { expiryMonth: 11, expiryYear: 2025 }
  expect(hasExpired(card, new Date('2025-11-30T23:59:59Z'))).toBe(false)
  expect(hasExpired(card, new Date('2025-12-01T00:00:00Z'))).toBe(true)
})

it('lists the cards, and which have expired', async () => {
  expect((await listCards(db, NOW)).map(card => [card.last4, card.expiry, card.expired])).toEqual([
    ['4242', '12/2030', false],
    ['4444', '08/2028', false],
    ['0005', '11/2025', true],
  ])
})

it('turns a basket into an order, and empties it', async () => {
  expect(await placeOrder(db, basket, checkout, NOW, queueReceipt)).toBe(1001)
  expect(await getOrder(db, 1001)).toMatchObject({
    placedAt: NOW,
    totalCents: 1020,
    lines: [{ name: 'House blend beans, 250 g', quantity: 1, unitCents: 850 }],
    card: { brand: 'Visa', last4: '4242' },
    delivery: { town: 'Edinburgh', postcode: 'EH1 2QE' },
    receiptSent: false,
  })
  expect((await readBasket(db, basket)).lines).toEqual([])
  expect(queueReceipt).toHaveBeenCalledExactlyOnceWith(expect.anything(), 1001)
})

it('places one order for a basket that is paid for twice', async () => {
  const numbers = await Promise.all([
    placeOrder(db, basket, checkout, NOW, queueReceipt),
    placeOrder(db, basket, checkout, NOW, queueReceipt),
  ])
  expect(numbers).toEqual([1001, 1001])
  expect(await listOrders(db)).toHaveLength(1)
  expect(queueReceipt).toHaveBeenCalledOnce()
})

it('starts a new basket after the last was paid for', async () => {
  await placeOrder(db, basket, checkout, NOW, queueReceipt)
  const { id, basket: next } = await addToBasket(db, basket, { sku: 'MUG', quantity: 1 }, NOW)
  expect(id).not.toBe(basket)
  expect(next.lines.map(line => line.sku)).toEqual(['MUG'])
})

it('refuses an expired card, and leaves the basket as it was', async () => {
  await expect(placeOrder(db, basket, { ...checkout, cardId: EXPIRED }, NOW, queueReceipt)).rejects.toMatchObject({
    status: 402,
    details: { reason: 'card_expired', card: 'Visa ending 0005', expiry: '11/2025' },
  })
  expect((await readBasket(db, basket)).lines).toHaveLength(1)
})

it('refuses a total that is not the one that was shown', async () => {
  await addToBasket(db, basket, { sku: 'BEANS-250', quantity: 1 }, NOW)
  await expect(placeOrder(db, basket, checkout, NOW, queueReceipt)).rejects.toMatchObject({
    status: 409,
    details: { reason: 'total_changed' },
  })
  expect(await listOrders(db)).toEqual([])
})

it('lists the newest order first', async () => {
  await placeOrder(db, basket, checkout, NOW, queueReceipt)
  const { id } = await addToBasket(db, undefined, { sku: 'BEANS-250', quantity: 1 }, NOW)
  await placeOrder(db, id, checkout, NOW, queueReceipt)
  expect((await listOrders(db)).map(order => order.number)).toEqual([1002, 1001])
})

it('refuses to be paid for nothing', async () => {
  await expect(placeOrder(db, undefined, checkout, NOW, queueReceipt)).rejects.toMatchObject({
    details: { reason: 'basket_empty' },
  })
})

it('places no order when its receipt cannot be queued', async () => {
  queueReceipt.mockRejectedValue(new Error('no queue'))
  await expect(placeOrder(db, basket, checkout, NOW, queueReceipt)).rejects.toThrow('no queue')
  expect(await listOrders(db)).toEqual([])
  expect((await readBasket(db, basket)).lines).toHaveLength(1)
})

it('sends a receipt once, however often its job runs', async () => {
  await placeOrder(db, basket, checkout, NOW, queueReceipt)
  const send = vi.fn(async () => {})
  send.mockRejectedValueOnce(new Error('the mail provider is down'))
  await expect(sendReceipt(db, 1001, send, () => NOW)).rejects.toThrow('the mail provider is down')
  expect(await getOrder(db, 1001)).toMatchObject({ receiptSent: false })

  await sendReceipt(db, 1001, send, () => NOW)
  await sendReceipt(db, 1001, send, () => NOW)
  expect(send).toHaveBeenCalledTimes(2)
  expect(send).toHaveBeenLastCalledWith({
    to: 'sam@example.com',
    subject: 'Order 1001 confirmed',
    text: 'Thank you for your order.\n1 × House blend beans, 250 g\nYou paid £10.20 with your Visa ending 4242.',
  })
  expect(await getOrder(db, 1001)).toMatchObject({ receiptSent: true })
})
