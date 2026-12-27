const money = new Intl.NumberFormat('en-GB', { style: 'currency', currency: 'GBP' })

const date = new Intl.DateTimeFormat('en-GB', { day: 'numeric', month: 'long', year: 'numeric', timeZone: 'UTC' })

/** Whole pence as pounds, such as `£1,234.50`. */
export function formatMoney(pence: number): string {
  return money.format(pence / 100)
}

/** An ISO time as its date in UTC, such as `1 January 2026`. */
export function formatDate(iso: string): string {
  return date.format(new Date(iso))
}
