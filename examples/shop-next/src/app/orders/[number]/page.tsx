import type { Metadata } from "next";
import { notFound } from "next/navigation";
import { Suspense } from "react";

import { OrderSummary } from "@/components/order-summary";
import { Loading, PageHeading, Panel } from "@/components/page";
import { getOrder } from "@/data/orders";
import { hasJustPlaced } from "@/data/session";
import { date, money } from "@/lib/format";

import { ThankYou } from "./thank-you";

type Props = PageProps<"/orders/[number]">;

export async function generateMetadata({ params }: Props): Promise<Metadata> {
  const order = await find(params);
  return { title: order ? `Order ${order.number}` : "Page not found" };
}

export default function OrderPage({ params }: Props) {
  return (
    <Suspense fallback={<Loading>Fetching your order…</Loading>}>
      <Order params={params} />
    </Suspense>
  );
}

async function Order({ params }: Pick<Props, "params">) {
  const order = await find(params);
  if (!order) notFound();

  return (
    <>
      {(await hasJustPlaced(order.number)) && <ThankYou />}
      <PageHeading>Order {order.number}</PageHeading>
      <div className="grid items-start gap-8 lg:grid-cols-[1fr_20rem]">
        <div className="flex flex-col gap-6 rounded-3xl bg-white p-6">
          <p>Placed on {date(order.placedAt)}.</p>
          <ul className="divide-y-2 divide-enamel">
            {order.lines.map((line) => (
              <li key={line.id} className="flex justify-between gap-4 py-3">
                <span>
                  {line.quantity} × {line.name}
                </span>
                <span className="font-bold tabular-nums">
                  {money(line.price * line.quantity)}
                </span>
              </li>
            ))}
          </ul>
          <div>
            <h2 className="font-display text-lg font-bold">Delivery</h2>
            <address className="not-italic">
              {order.deliveryName}
              <br />
              {order.deliveryAddress}
              <br />
              {order.deliveryTown}
              <br />
              {order.deliveryPostcode}
            </address>
          </div>
        </div>
        <Panel className="flex flex-col gap-4">
          <OrderSummary totals={order} discountCode={order.discountCode} />
          <p>
            Paid {money(order.total)} with {order.paidWith}.
          </p>
          <p>
            {order.receiptSentAt
              ? `A receipt was sent to ${order.email}.`
              : `A receipt is on its way to ${order.email}.`}
          </p>
        </Panel>
      </div>
    </>
  );
}

async function find(params: Props["params"]) {
  const { number } = await params;
  // Nine digits are as many as an order's number can have.
  return /^[1-9]\d{0,8}$/.test(number) ? getOrder(+number) : undefined;
}
