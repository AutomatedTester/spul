"use client";

import { useActionState, useId } from "react";

import { SubmitButton } from "@/components/submit-button";
import { money } from "@/lib/format";

import { applyDiscount, removeDiscount } from "./actions";

interface Props {
  /** The code on the basket, if there is one. */
  code: string | null;
  /** The subtotal it needs, when the basket has fallen below it. */
  needs: number | null;
}

export function Discount({ code, needs }: Props) {
  if (!code) return <DiscountForm />;
  return (
    <form action={removeDiscount} className="flex flex-col items-start gap-2">
      {needs === null ? (
        <p className="font-semibold text-cobalt">{code} applied.</p>
      ) : (
        <p className="font-semibold text-rust">
          {code} needs a subtotal of {money(needs)} or more.
        </p>
      )}
      <SubmitButton look="quiet">Remove {code}</SubmitButton>
    </form>
  );
}

function DiscountForm() {
  const [state, action] = useActionState(applyDiscount, {});
  const problem = useId();
  return (
    <form action={action}>
      <div className="flex items-end gap-2">
        <label className="flex min-w-0 flex-1 flex-col gap-1 text-sm font-semibold">
          Discount code
          <input
            name="code"
            defaultValue={state.code}
            autoComplete="off"
            autoCapitalize="characters"
            aria-invalid={state.problem ? true : undefined}
            aria-describedby={state.problem ? problem : undefined}
            className="w-full rounded-xl border-2 border-cobalt/30 bg-white px-3 py-1.5 text-base aria-invalid:border-rust"
          />
        </label>
        <SubmitButton look="quiet" className="py-2">
          Apply
        </SubmitButton>
      </div>
      <p
        id={problem}
        aria-live="polite"
        className="mt-2 text-sm font-semibold text-rust empty:hidden"
      >
        {state.problem}
      </p>
    </form>
  );
}
