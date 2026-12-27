import { describe, expect, it } from 'vitest'
import { percentOf, tierFor, total } from '../../server/services/pricing'

const TIERS = [
  { code: 'WELCOME10', fromCents: 0, percent: 10 },
  { code: 'BULK', fromCents: 10000, percent: 10 },
  { code: 'BULK', fromCents: 5000, percent: 5 },
]
const line = (unitCents: number, quantity = 1) => ({ sku: 'X', name: 'X', unitCents, quantity })

it('rounds a percentage half up', () => {
  expect(percentOf(5, 10)).toBe(1)
  expect(percentOf(4, 10)).toBe(0)
  expect(percentOf(3995, 20)).toBe(799)
})

describe('tierFor', () => {
  it.each([[5000, 5], [9999, 5], [10000, 10]])('finds the tier for a subtotal of %i', (subtotal, percent) => {
    expect(tierFor('BULK', subtotal, TIERS)).toMatchObject({ percent })
  })

  it('says how much a code needs, from its lowest tier', () => {
    expect(tierFor('BULK', 4999, TIERS)).toEqual({ reason: 'code_needs_more', code: 'BULK', fromCents: 5000 })
  })

  it('does not know every code', () => {
    expect(tierFor('NOPE', 5000, TIERS)).toEqual({ reason: 'unknown_code', code: 'NOPE' })
  })
})

it('takes the discount off, then adds VAT to what is left', () => {
  expect(total([line(1200, 2), line(850)], null)).toMatchObject({ subtotalCents: 3250, vatCents: 650, totalCents: 3900 })
  expect(total([line(1200, 2), line(850)], TIERS[0]!)).toEqual({
    subtotalCents: 3250,
    discount: { code: 'WELCOME10', percent: 10, cents: 325 },
    vatCents: 585,
    totalCents: 3510,
  })
})
