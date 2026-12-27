import type { Metadata } from "next";
import { Suspense } from "react";

import { OrderSummary } from "@/components/order-summary";
import { Loading, PageHeading, Panel, TextLink } from "@/components/page";
import { getBasket } from "@/data/basket";
import { getCustomer } from "@/data/customer";
import { getBasketId } from "@/data/session";
import { cardName, expiry, hasExpired } from "@/lib/cards";

import { CheckoutForm } from "./checkout-form";

export const metadata: Metadata = { title: "Checkout" };

export default function CheckoutPage() {
  return (
    <>
      <PageHeading>Checkout</PageHeading>
      <Suspense fallback={<Loading>Getting your order ready…</Loading>}>
        <Checkout />
      </Suspense>
    </>
  );
}

async function Checkout() {
  const [basket, customer] = await Promise.all([
    getBasketId().then((id) => getBasket(id)),
    getCustomer(),
  ]);
  if (!basket?.lines.length) {
    return (
      <>
        <p className="mb-6 text-lg">Your basket is empty.</p>
        <TextLink href="/">Find something to drink</TextLink>
      </>
    );
  }

  const now = new Date();
  const cards = customer.cards.map((card) => ({
    id: card.id,
    label: `${cardName(card)}, ${hasExpired(card, now) ? "expired" : "expires"} ${expiry(card)}`,
  }));
  return (
    <div className="grid items-start gap-8 lg:grid-cols-[1fr_20rem]">
      <CheckoutForm
        // A new basket is a new order, so nothing is left over from the last.
        key={basket.id}
        cards={cards}
        total={basket.totals.total}
      />
      <Panel className="order-first lg:order-last">
        <OrderSummary
          totals={basket.totals}
          discountCode={basket.discountCode}
        />
      </Panel>
    </div>
  );
}
