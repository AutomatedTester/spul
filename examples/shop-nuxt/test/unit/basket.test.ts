import { afterAll, beforeAll, describe, expect, it } from 'vitest'
import { addToBasket, applyCode, changeQuantity, readBasket, removeCode, removeLine } from '../../server/services/basket'
import { findProducts, getProduct } from '../../server/services/products'
import type { Db } from '../../server/services/types'
import { createDb } from './db'

const NOW = new Date('2026-01-01T09:00:00Z')
let db: Db
let close: () => Promise<void>
beforeAll(async () => ({ db, close } = await createDb()))
afterAll(() => close())

/** A new basket holding these, and its id. */
async function basketOf(...items: [sku: string, quantity: number][]) {
  let id: string | undefined
  for (const [sku, quantity] of items) ({ id } = await addToBasket(db, id, { sku, quantity }, NOW))
  return id!
}

describe('the catalogue', () => {
  const names = async (search?: string) => (await findProducts(db, search)).map(product => product.sku)

  it('is searched for every word, in names and descriptions, whatever their case', async () => {
    expect(await names()).toEqual(['BEANS-250', 'MUG', 'FILTERS-100', 'GRINDER'])
    expect(await names('campfire MUG')).toEqual(['MUG'])
    expect(await names('mug grinder')).toEqual([])
  })

  it('takes what is typed as it is, not as a pattern', async () => {
    expect(await names('%')).toEqual([])
    expect(await names('_')).toEqual([])
  })

  it('refuses a product it does not have', async () => {
    await expect(getProduct(db, 'teapot')).rejects.toMatchObject({ status: 404 })
  })
})

describe('the basket', () => {
  it('is empty before anything is added, and when nobody knows it', async () => {
    expect(await readBasket(db, undefined)).toMatchObject({ lines: [], totalCents: 0 })
    expect(await readBasket(db, crypto.randomUUID())).toMatchObject({ lines: [], totalCents: 0 })
  })

  it('adds to a line it has, and keeps the order they were first added in', async () => {
    const id = await basketOf(['MUG', 1], ['BEANS-250', 1], ['MUG', 2])
    const { lines } = await readBasket(db, id)
    expect(lines.map(({ sku, quantity }) => [sku, quantity])).toEqual([['MUG', 3], ['BEANS-250', 1]])
  })

  it('holds at most 99 of a product', async () => {
    const id = await basketOf(['MUG', 98])
    await expect(addToBasket(db, id, { sku: 'MUG', quantity: 2 }, NOW)).rejects.toMatchObject({
      details: { reason: 'too_many' },
    })
    await changeQuantity(db, id, 'MUG', 5)
    expect((await readBasket(db, id)).lines[0]!.quantity).toBe(99)
  })

  it('loses a line at one fewer than one, or when it is removed', async () => {
    const id = await basketOf(['MUG', 1], ['BEANS-250', 3], ['GRINDER', 1])
    expect((await changeQuantity(db, id, 'MUG', -1)).lines).toHaveLength(2)
    const left = await removeLine(db, id, 'BEANS-250')
    expect(left.lines.map(line => line.sku)).toEqual(['GRINDER'])
  })

  it('has a code until it is removed', async () => {
    const id = await basketOf(['MUG', 2], ['BEANS-250', 1])
    expect(await applyCode(db, id, 'WELCOME10')).toMatchObject({ code: 'WELCOME10', codeProblem: null, totalCents: 3510 })
    expect(await removeCode(db, id)).toMatchObject({ code: null, discount: null, totalCents: 3900 })
  })

  it('refuses a code that does not apply, and says when one stops applying', async () => {
    const id = await basketOf(['MUG', 5])
    await expect(applyCode(db, id, 'NOPE')).rejects.toMatchObject({ details: { reason: 'unknown_code' } })
    expect(await applyCode(db, id, 'BULK')).toMatchObject({ discount: { percent: 5 } })
    expect(await changeQuantity(db, id, 'MUG', -1)).toMatchObject({
      code: 'BULK',
      codeProblem: { reason: 'code_needs_more', fromCents: 5000 },
      discount: null,
    })
  })
})
