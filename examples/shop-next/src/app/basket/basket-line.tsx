import Link from "next/link";
import { useId } from "react";

import { SubmitButton } from "@/components/submit-button";
import { type BasketLine as Line, MAX_QUANTITY } from "@/data/basket";
import { money } from "@/lib/format";

import { changeQuantity, removeItem } from "./actions";

export function BasketLine({ line }: { line: Line }) {
  const name = useId();
  const { productId, slug, price, quantity } = line;
  return (
    <div
      role="group"
      aria-labelledby={name}
      className="grid grid-cols-[1fr_auto] gap-x-4 gap-y-1 py-5"
    >
      <h2 id={name} className="font-display text-lg font-bold">
        <Link href={`/products/${slug}`} className="hover:text-cobalt">
          {line.name}
        </Link>
      </h2>
      <p className="text-right text-lg font-bold tabular-nums">
        {money(price * quantity)}
      </p>
      <p className="text-ink/70 tabular-nums">
        {quantity} × {money(price)}
      </p>
      <form className="col-span-2 mt-2 flex gap-2">
        <SubmitButton
          look="quiet"
          formAction={changeQuantity.bind(null, productId, -1)}
        >
          One fewer
        </SubmitButton>
        <SubmitButton
          look="quiet"
          formAction={changeQuantity.bind(null, productId, 1)}
          disabled={quantity >= MAX_QUANTITY}
        >
          One more
        </SubmitButton>
        <SubmitButton
          look="quiet"
          formAction={removeItem.bind(null, productId)}
          className="ml-auto"
        >
          Remove
        </SubmitButton>
      </form>
    </div>
  );
}
