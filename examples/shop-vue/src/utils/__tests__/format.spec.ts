import { describe, expect, it } from 'vitest'
import { describeCard, describeCodeRefusal, formatDate, formatMoney } from '../format'

describe('formatMoney', () => {
  it.each([
    [0, '£0.00'],
    [5, '£0.05'],
    [1020, '£10.20'],
    [123450, '£1,234.50'],
  ])('reads %i pence as %s', (cents, read) => {
    expect(formatMoney(cents)).toBe(read)
  })
})

it('reads a moment as its day in UTC, wherever the reader is', () => {
  expect(formatDate('2026-01-01T23:59:59Z')).toBe('1 January 2026')
  expect(formatDate('2026-01-01T00:00:00Z')).toBe('1 January 2026')
})

it('says whether a card has expired', () => {
  const card = { id: 1, brand: 'Visa', last4: '4242', expiry: '12/2030', expired: false }
  expect(describeCard(card)).toBe('Visa ending 4242, expires 12/2030')
  expect(describeCard({ ...card, expired: true })).toBe('Visa ending 4242, expired 12/2030')
})

it('says why a code takes nothing off', () => {
  expect(describeCodeRefusal({ error: 'unknown_code' }, 'NOPE')).toBe(
    'NOPE is not a discount code.',
  )
  expect(describeCodeRefusal({ error: 'code_needs_more', min_subtotal_cents: 5000 }, 'BULK')).toBe(
    'BULK needs a subtotal of £50.00 or more.',
  )
})
