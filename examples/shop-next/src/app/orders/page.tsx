import type { Metadata } from "next";
import { Suspense } from "react";

import { Loading, PageHeading, TextLink } from "@/components/page";
import { getOrders } from "@/data/orders";
import { date, money } from "@/lib/format";

export const metadata: Metadata = { title: "Orders" };

export default function OrdersPage() {
  return (
    <>
      <PageHeading>Orders</PageHeading>
      <Suspense fallback={<Loading>Fetching your orders…</Loading>}>
        <Orders />
      </Suspense>
    </>
  );
}

async function Orders() {
  const orders = await getOrders();
  if (orders.length === 0) {
    return <p className="text-lg">You have not ordered anything yet.</p>;
  }
  return (
    <ul className="divide-y-2 divide-enamel rounded-3xl bg-white px-6">
      {orders.map((order) => (
        <li
          key={order.number}
          className="flex flex-wrap items-baseline gap-x-6 gap-y-1 py-5"
        >
          <TextLink href={`/orders/${order.number}`}>
            Order {order.number}
          </TextLink>
          <time dateTime={order.placedAt.toISOString()}>
            {date(order.placedAt)}
          </time>
          <span className="ml-auto font-bold tabular-nums">
            {money(order.total)}
          </span>
        </li>
      ))}
    </ul>
  );
}
