import type { ReactNode } from 'react'

/** A page's title, on the page and on its tab. */
export function PageTitle({ children }: { children: string }) {
  return (
    <>
      <title>{`${children} · Slow Morning Coffee`}</title>
      <h1 className="mb-6 text-3xl font-bold tracking-tight sm:text-4xl">{children}</h1>
    </>
  )
}

export function Panel({ children }: { children: ReactNode }) {
  return <div className="rounded-2xl bg-pine-50 p-6">{children}</div>
}
