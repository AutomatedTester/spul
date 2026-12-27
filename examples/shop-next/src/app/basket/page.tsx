import type { Metadata } from "next";
import { Suspense } from "react";

import { FreshOnVisit } from "@/components/fresh-on-visit";
import { OrderSummary } from "@/components/order-summary";
import { Loading, PageHeading, Panel, TextLink } from "@/components/page";
import { getBasket } from "@/data/basket";
import { getBasketId } from "@/data/session";

import { BasketLine } from "./basket-line";
import { Discount } from "./discount";

export const metadata: Metadata = { title: "Basket" };

export default function BasketPage() {
  return (
    <>
      <PageHeading>Basket</PageHeading>
      <Suspense fallback={<Loading>Fetching your basket…</Loading>}>
        <Basket />
      </Suspense>
    </>
  );
}

async function Basket() {
  const basket = await getBasket(await getBasketId());
  if (!basket?.lines.length) {
    return (
      <>
        <p className="mb-6 text-lg">Your basket is empty.</p>
        <TextLink href="/">Find something to drink</TextLink>
      </>
    );
  }

  return (
    <div className="grid items-start gap-8 lg:grid-cols-[1fr_20rem]">
      <div className="divide-y-2 divide-enamel rounded-3xl bg-white px-6">
        {basket.lines.map((line) => (
          <BasketLine key={line.productId} line={line} />
        ))}
      </div>
      <Panel className="flex flex-col gap-6">
        <OrderSummary
          totals={basket.totals}
          discountCode={basket.discountCode}
        />
        <FreshOnVisit>
          <Discount code={basket.discountCode} needs={basket.discountNeeds} />
        </FreshOnVisit>
        <TextLink
          href="/checkout"
          className="rounded-full bg-cobalt px-6 py-3 text-center text-white no-underline hover:bg-ink"
        >
          Check out
        </TextLink>
      </Panel>
    </div>
  );
}
