"use client";

import { useActionState } from "react";

import { addToBasket } from "@/app/basket/actions";
import { SubmitButton } from "@/components/submit-button";

export function AddToBasket({ slug }: { slug: string }) {
  const [state, action] = useActionState(addToBasket, {});
  return (
    <form action={action} noValidate>
      <input type="hidden" name="slug" value={slug} />
      <div className="flex items-end gap-4">
        <label className="flex flex-col gap-1 text-sm font-semibold">
          Quantity
          <input
            type="number"
            name="quantity"
            min={1}
            max={99}
            defaultValue={state.quantity ?? 1}
            aria-invalid={state.problem ? true : undefined}
            className="w-24 rounded-xl border-2 border-cobalt/30 bg-white px-4 py-3 text-base aria-invalid:border-rust"
          />
        </label>
        <SubmitButton pendingLabel="Adding…">Add to basket</SubmitButton>
      </div>
      {state.problem && (
        <p role="alert" className="mt-4 font-semibold text-rust">
          {state.problem}
        </p>
      )}
      <p role="status" className="mt-4 font-semibold text-cobalt">
        {state.added}
      </p>
    </form>
  );
}
