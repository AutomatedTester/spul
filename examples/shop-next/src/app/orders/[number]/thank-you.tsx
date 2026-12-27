"use client";

import { useEffect, useRef, useState } from "react";

/** Thanks a person for the order they have just placed, and only then. */
export function ThankYou() {
  const [shown, setShown] = useState(true);
  const leaving = useRef<ReturnType<typeof setTimeout>>(undefined);

  useEffect(() => {
    // Strict mode stops and starts effects at once, which is not leaving.
    clearTimeout(leaving.current);
    document.cookie = "placed=; path=/; max-age=0";
    return () => {
      // Next.js keeps the page for the back button, without this.
      leaving.current = setTimeout(() => setShown(false));
    };
  }, []);

  if (!shown) return null;
  return (
    <p
      role="status"
      className="mb-8 rounded-2xl bg-mustard px-5 py-4 text-lg font-semibold"
    >
      Thank you. Your order is confirmed.
    </p>
  );
}
