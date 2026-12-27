import type { Card, CodeRefusal } from '@/api/types'

const money = new Intl.NumberFormat('en-GB', { style: 'currency', currency: 'GBP' })
const day = new Intl.DateTimeFormat('en-GB', { dateStyle: 'long', timeZone: 'UTC' })

/** Whole pence as pounds, such as £1,234.50. */
export function formatMoney(cents: number): string {
  return money.format(cents / 100)
}

/** A moment as its day in UTC, such as 1 January 2026. */
export function formatDate(iso: string): string {
  return day.format(new Date(iso))
}

export function describeCard(card: Card): string {
  return `${card.brand} ending ${card.last4}, ${card.expired ? 'expired' : 'expires'} ${card.expiry}`
}

/** Why a discount code takes nothing off. */
export function describeCodeRefusal(refusal: CodeRefusal, code: string): string {
  const name = refusal.code ?? code
  return refusal.error === 'code_needs_more' && refusal.min_subtotal_cents !== undefined
    ? `${name} needs a subtotal of ${formatMoney(refusal.min_subtotal_cents)} or more.`
    : `${name} is not a discount code.`
}
