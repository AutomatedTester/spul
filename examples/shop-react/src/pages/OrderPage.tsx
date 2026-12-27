import { useQuery } from '@tanstack/react-query'
import { useEffect, useState } from 'react'
import { useLocation, useNavigate, useParams } from 'react-router'
import { isRefusal } from '../api/client'
import { orderQuery } from '../api/orders'
import type { Order } from '../api/types'
import { Loading, SomethingWentWrong } from '../components/Notice'
import { PageTitle, Panel } from '../components/Page'
import { Totals } from '../components/Totals'
import { formatDate, formatMoney } from '../lib/format'
import { NotFound } from './NotFoundPage'

export function Component() {
  const { number = '' } = useParams()
  const { data: order, error, refetch } = useQuery(orderQuery(number))

  if (order) return <OrderDetails key={order.number} order={order} />
  if (isRefusal(error, 'unknown_order')) return <NotFound />
  return (
    <>
      <PageTitle>{`Order ${number}`}</PageTitle>
      {error ? <SomethingWentWrong onRetry={refetch} /> : <Loading />}
    </>
  )
}

/** Whether the customer has just placed this order. The browser keeps a
 * page's state when it is loaded again, so it is cleared once it is read. */
function useJustPlaced(): boolean {
  const { state } = useLocation()
  const navigate = useNavigate()
  const [justPlaced] = useState(() => state?.justPlaced === true)
  useEffect(() => {
    if (state !== null) void navigate('.', { replace: true, state: null, preventScrollReset: true })
  }, [state, navigate])
  return justPlaced
}

function OrderDetails({ order }: { order: Order }) {
  const justPlaced = useJustPlaced()
  return (
    <>
      <PageTitle>{`Order ${order.number}`}</PageTitle>
      {justPlaced && (
        <p role="status" className="mb-6 rounded-lg bg-honey/25 px-4 py-3 text-lg font-semibold">
          Thank you. Your order is confirmed.
        </p>
      )}
      <div className="grid items-start gap-10 lg:grid-cols-[1fr_22rem]">
        <div className="space-y-6">
          <p>Placed on {formatDate(order.placed_at)}.</p>
          <ul aria-label="Items" className="divide-y divide-pine-100 border-y border-pine-100">
            {order.lines.map((line) => (
              <li key={line.sku} className="flex justify-between gap-4 py-3">
                <span>
                  {line.quantity} × {line.name}
                </span>
                <span className="tabular-nums">{formatMoney(line.line_cents)}</span>
              </li>
            ))}
          </ul>
          {order.delivery && (
            <section>
              <h2 className="mb-1 font-bold">Delivered to</h2>
              <address className="not-italic">
                {order.delivery.name}
                <br />
                {order.delivery.address}
                <br />
                {order.delivery.town} {order.delivery.postcode}
              </address>
            </section>
          )}
        </div>
        <Panel>
          <Totals quote={order} caption="Order summary" />
          <div className="mt-6 space-y-2 border-t border-pine-900/20 pt-6">
            <p>
              Paid {formatMoney(order.total_cents)} with {order.card.brand} ending {order.card.last4}.
            </p>
            <p>
              {order.email.status === 'sent' ? 'A receipt was sent to' : 'A receipt is on its way to'} {order.email.to}.
            </p>
          </div>
        </Panel>
      </div>
    </>
  )
}
