import { useQuery } from '@tanstack/react-query'
import { Link } from 'react-router'
import { ordersQuery } from '../api/orders'
import type { OrderSummary } from '../api/types'
import { Loading, SomethingWentWrong } from '../components/Notice'
import { PageTitle } from '../components/Page'
import { formatDate, formatMoney } from '../lib/format'

export function Component() {
  const { data: orders, isError, refetch } = useQuery(ordersQuery)
  return (
    <>
      <PageTitle>Orders</PageTitle>
      {orders ? <Orders orders={orders} /> : isError ? <SomethingWentWrong onRetry={refetch} /> : <Loading />}
    </>
  )
}

function Orders({ orders }: { orders: OrderSummary[] }) {
  if (orders.length === 0) return <p>You have not ordered anything yet.</p>
  return (
    <ul className="max-w-2xl divide-y divide-pine-100">
      {orders.map((order) => (
        <li key={order.number} className="flex flex-wrap items-baseline gap-x-6 py-4">
          <Link to={`/orders/${order.number}`} className="font-semibold text-pine-700 underline">
            Order {order.number}
          </Link>
          <time dateTime={order.placed_at} className="flex-1">
            {formatDate(order.placed_at)}
          </time>
          <span className="font-semibold tabular-nums">{formatMoney(order.total_cents)}</span>
        </li>
      ))}
    </ul>
  )
}
