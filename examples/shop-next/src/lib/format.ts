const pounds = new Intl.NumberFormat("en-GB", {
  style: "currency",
  currency: "GBP",
});

const longDate = new Intl.DateTimeFormat("en-GB", {
  dateStyle: "long",
  timeZone: "UTC",
});

/** Whole pence as pounds: 123450 is £1,234.50. */
export function money(pence: number) {
  return pounds.format(pence / 100);
}

/** A day, as 1 January 2026. */
export function date(at: Date) {
  return longDate.format(at);
}
