"use client";

import type { ComponentProps, ReactNode } from "react";
import { useFormStatus } from "react-dom";

interface Props extends ComponentProps<"button"> {
  look?: "primary" | "quiet";
  /** What it says while the form is on its way. */
  pendingLabel?: ReactNode;
}

const looks = {
  primary: "bg-cobalt text-white hover:bg-ink px-6 py-3 font-semibold",
  quiet:
    "border-2 border-cobalt/30 text-cobalt hover:border-cobalt px-3 py-1.5 text-sm font-semibold",
};

/**
 * A form's button. Pressing it again does nothing until the form has an answer.
 * It is not disabled meanwhile, since that would take the keyboard's focus away.
 */
export function SubmitButton({
  look = "primary",
  pendingLabel,
  className = "",
  children,
  ...props
}: Props) {
  const { pending } = useFormStatus();
  return (
    <button
      type="submit"
      aria-disabled={pending || undefined}
      onClick={(event) => {
        if (pending) event.preventDefault();
      }}
      className={`rounded-full transition-colors disabled:cursor-default disabled:opacity-50 aria-disabled:cursor-default aria-disabled:opacity-50 ${looks[look]} ${className}`}
      {...props}
    >
      {pending && pendingLabel ? pendingLabel : children}
    </button>
  );
}
