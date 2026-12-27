import type { ReactNode } from 'react'
import type { Quote } from '../api/types'
import { formatMoney } from '../lib/format'

/** What a basket or an order comes to. */
export function Totals({ quote, caption }: { quote: Quote; caption: string }) {
  const { discount } = quote
  return (
    <table className="w-full">
      <caption className="mb-3 text-left text-lg font-bold">{caption}</caption>
      <tbody>
        <Row name="Subtotal">{formatMoney(quote.subtotal_cents)}</Row>
        {discount && (
          <Row name={`Discount ${discount.code} (${discount.percent}%)`}>−{formatMoney(discount.cents)}</Row>
        )}
        <Row name="VAT">{formatMoney(quote.tax_cents)}</Row>
      </tbody>
      <tfoot className="border-t border-pine-900/20 text-lg font-bold">
        <Row name="Total">{formatMoney(quote.total_cents)}</Row>
      </tfoot>
    </table>
  )
}

function Row({ name, children }: { name: string; children: ReactNode }) {
  return (
    <tr>
      <th scope="row" className="py-1.5 text-left font-[inherit]">
        {name}
      </th>
      <td className="py-1.5 text-right tabular-nums">{children}</td>
    </tr>
  )
}
