"use client";

import { useEffect } from "react";

export default function ErrorPage({
  error,
  retry,
}: {
  error: unknown;
  retry: () => void;
}) {
  useEffect(() => {
    console.error(error);
  }, [error]);

  return (
    <div className="flex flex-col items-start gap-6">
      <p role="alert" className="font-display text-2xl font-bold">
        Something went wrong. Try again in a moment.
      </p>
      <button
        type="button"
        onClick={retry}
        className="rounded-full bg-cobalt px-6 py-3 font-semibold text-white hover:bg-ink"
      >
        Try again
      </button>
    </div>
  );
}
