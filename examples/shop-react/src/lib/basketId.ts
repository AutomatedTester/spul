import { useSyncExternalStore } from 'react'

// The basket itself is on the server. The browser only remembers which one is
// its own, in localStorage, so every tab shares it and it outlives them all.
const KEY = 'basket'

const listeners = new Set<() => void>()

function subscribe(listener: () => void): () => void {
  listeners.add(listener)
  // `storage` fires in the other tabs only.
  window.addEventListener('storage', listener)
  return () => {
    listeners.delete(listener)
    window.removeEventListener('storage', listener)
  }
}

export function readBasketId(): number | null {
  const id = Number(localStorage.getItem(KEY))
  return Number.isSafeInteger(id) && id > 0 ? id : null
}

export function rememberBasketId(id: number): void {
  localStorage.setItem(KEY, String(id))
  for (const listener of listeners) listener()
}

/** Forgets the basket `id`, unless another tab has started a new one since. */
export function forgetBasketId(id: number): void {
  if (readBasketId() !== id) return
  localStorage.removeItem(KEY)
  for (const listener of listeners) listener()
}

export function useBasketId(): number | null {
  return useSyncExternalStore(subscribe, readBasketId)
}
