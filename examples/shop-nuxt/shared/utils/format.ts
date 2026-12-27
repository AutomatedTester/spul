const money = new Intl.NumberFormat('en-GB', { style: 'currency', currency: 'GBP' })
const day = new Intl.DateTimeFormat('en-GB', { dateStyle: 'long', timeZone: 'UTC' })

/** Whole pence as pounds, such as £1,234.50. */
export function formatMoney(cents: number): string {
  return money.format(cents / 100)
}

/** A moment as its day in UTC, such as 1 January 2026. */
export function formatDate(moment: string | Date): string {
  return day.format(new Date(moment))
}
