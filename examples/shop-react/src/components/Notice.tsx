import type { ReactNode } from 'react'
import { Button } from './Button'

export function Alert({ children }: { children: ReactNode }) {
  return (
    <div role="alert" className="rounded-lg border-l-4 border-brick bg-brick/5 px-4 py-3 text-brick">
      {children}
    </div>
  )
}

/** What is wrong when the shop cannot be reached, or answers with nonsense. */
export function SomethingWentWrong({ onRetry }: { onRetry?: () => void }) {
  return (
    <div className="space-y-4">
      <Alert>
        <p>Something went wrong. Try again in a moment.</p>
      </Alert>
      {onRetry && (
        <Button look="quiet" onClick={onRetry}>
          Try again
        </Button>
      )}
    </div>
  )
}

export function Loading() {
  return (
    <p aria-busy="true" className="animate-pulse py-8 text-pine-700">
      Loading…
    </p>
  )
}
