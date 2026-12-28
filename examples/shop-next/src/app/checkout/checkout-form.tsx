"use client";

import { useActionState, useEffect, useId, useRef } from "react";

import { SubmitButton } from "@/components/submit-button";
import { money } from "@/lib/format";

import { pay } from "./actions";

interface Props {
  cards: { id: number; label: string }[];
  /** In whole pence. */
  total: number;
}

export function CheckoutForm({ cards, total }: Props) {
  const [{ values, errors, problem }, action] = useActionState(pay, {});
  const form = useRef<HTMLFormElement>(null);
  const cardError = useId();

  // Takes a person to the first thing to put right.
  useEffect(() => {
    if (errors) {
      form.current
        ?.querySelector<HTMLElement>(
          "[aria-invalid=true], [data-invalid] input",
        )
        ?.focus();
    }
  }, [errors]);

  const field = (name: "name" | "address" | "town" | "postcode") => ({
    name,
    defaultValue: values?.[name],
    error: errors?.[name]?.[0],
  });

  return (
    <form
      ref={form}
      action={action}
      className="flex flex-col gap-8 rounded-3xl bg-white p-6"
    >
      <input type="hidden" name="total" value={total} />

      <fieldset className="flex flex-col gap-4">
        <legend className="mb-4 font-display text-xl font-bold">
          Where shall we send it?
        </legend>
        <Field label="Full name" autoComplete="name" {...field("name")} />
        <Field
          label="Address"
          autoComplete="street-address"
          {...field("address")}
        />
        <div className="grid gap-4 sm:grid-cols-[1fr_10rem]">
          <Field
            label="Town or city"
            autoComplete="address-level2"
            {...field("town")}
          />
          <Field
            label="Postcode"
            autoComplete="postal-code"
            {...field("postcode")}
          />
        </div>
      </fieldset>

      <fieldset
        data-invalid={errors?.card ? true : undefined}
        aria-describedby={errors?.card ? cardError : undefined}
      >
        <legend className="mb-4 font-display text-xl font-bold">
          Which card?
        </legend>
        <div className="flex flex-col gap-2">
          {cards.map((card) => (
            <label
              key={card.id}
              className="flex items-center gap-3 rounded-xl border-2 border-cobalt/30 px-4 py-3 has-checked:border-cobalt"
            >
              <input
                type="radio"
                name="card"
                value={card.id}
                defaultChecked={values?.card === String(card.id)}
                className="size-4 accent-cobalt"
              />
              {card.label}
            </label>
          ))}
        </div>
        <FieldError id={cardError}>{errors?.card?.[0]}</FieldError>
      </fieldset>

      {problem && (
        <p role="alert" className="font-semibold text-rust">
          {problem}
        </p>
      )}
      <SubmitButton pendingLabel="Paying…" className="self-start">
        Pay {money(total)}
      </SubmitButton>
    </form>
  );
}

function Field({
  label,
  error,
  ...input
}: {
  label: string;
  name: string;
  autoComplete: string;
  defaultValue?: string;
  error?: string;
}) {
  const id = useId();
  return (
    <div>
      <label htmlFor={id} className="mb-1 block text-sm font-semibold">
        {label}
      </label>
      <input
        id={id}
        aria-invalid={error ? true : undefined}
        aria-describedby={error ? `${id}-error` : undefined}
        className="w-full rounded-xl border-2 border-cobalt/30 px-4 py-2.5 aria-invalid:border-rust"
        {...input}
      />
      <FieldError id={`${id}-error`}>{error}</FieldError>
    </div>
  );
}

function FieldError({ id, children }: { id: string; children?: string }) {
  if (!children) return null;
  return (
    <p id={id} className="mt-1.5 text-sm font-semibold text-rust">
      {children}
    </p>
  );
}
