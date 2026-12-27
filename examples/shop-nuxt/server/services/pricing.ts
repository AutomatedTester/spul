import type { CodeProblem } from '#shared/utils/basket'

export interface PricedLine {
  sku: string
  name: string
  quantity: number
  unitCents: number
}

export interface Tier {
  code: string
  fromCents: number
  percent: number
}

export interface Totals {
  subtotalCents: number
  discount: { code: string, percent: number, cents: number } | null
  vatCents: number
  totalCents: number
}

const VAT_PERCENT = 20

/** A percentage of whole pence, rounded half up. */
export function percentOf(cents: number, percent: number): number {
  return Math.floor((cents * percent + 50) / 100)
}

export function subtotalOf(lines: PricedLine[]): number {
  return lines.reduce((sum, line) => sum + line.quantity * line.unitCents, 0)
}

/** What `code` takes off a subtotal, given its tiers, or why it takes nothing. */
export function tierFor(code: string, subtotalCents: number, tiers: Tier[]): Tier | CodeProblem {
  const own = tiers.filter(tier => tier.code === code).sort((a, b) => a.fromCents - b.fromCents)
  const lowest = own[0]
  if (!lowest) return { reason: 'unknown_code', code }
  return own.findLast(tier => tier.fromCents <= subtotalCents)
    ?? { reason: 'code_needs_more', code, fromCents: lowest.fromCents }
}

/** Adds up a basket: the discount comes off, then VAT is added to what is left. */
export function total(lines: PricedLine[], tier: Tier | null): Totals {
  const subtotalCents = subtotalOf(lines)
  const discount = tier && {
    code: tier.code,
    percent: tier.percent,
    cents: percentOf(subtotalCents, tier.percent),
  }
  const net = subtotalCents - (discount?.cents ?? 0)
  const vatCents = percentOf(net, VAT_PERCENT)
  return { subtotalCents, discount, vatCents, totalCents: net + vatCents }
}
