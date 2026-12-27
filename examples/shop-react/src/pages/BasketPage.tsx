import { useEffect, useId, useRef, useState, type FormEvent } from 'react'
import { Link } from 'react-router'
import { useApplyCode, useBasket, useRemoveCode, useSetQuantity } from '../api/basket'
import { ApiError, type Refusal } from '../api/client'
import type { Basket, QuoteLine } from '../api/types'
import { Button } from '../components/Button'
import { EmptyBasket } from '../components/EmptyBasket'
import { Loading, SomethingWentWrong } from '../components/Notice'
import { PageTitle, Panel } from '../components/Page'
import { FieldError, TextField } from '../components/TextField'
import { Totals } from '../components/Totals'
import { formatMoney } from '../lib/format'

export function Component() {
  const { basket, isError, refetch } = useBasket()
  return (
    <>
      <PageTitle>Basket</PageTitle>
      {basket === undefined ? (
        isError ? (
          <SomethingWentWrong onRetry={refetch} />
        ) : (
          <Loading />
        )
      ) : basket === null || basket.quote.lines.length === 0 ? (
        <EmptyBasket />
      ) : (
        <FullBasket basket={basket} />
      )}
    </>
  )
}

function FullBasket({ basket }: { basket: Basket }) {
  const setQuantity = useSetQuantity()
  const applyCode = useApplyCode()
  const removeCode = useRemoveCode()
  const refusal = applyCode.error ? explainRefusal(applyCode.error) : undefined
  const failed = setQuantity.isError || removeCode.isError || (applyCode.isError && refusal === undefined)

  // The quantity that is being asked for is shown at once, and goes again if
  // it is refused. What it all comes to is the API's to say.
  const asked = setQuantity.isPending ? setQuantity.variables : undefined
  const quantityOf = ({ sku, quantity }: QuoteLine) => (asked?.sku === sku && asked.quantity > 0 ? asked.quantity : quantity)

  // A change can take away the button that made it, and the keyboard's focus
  // with it. What is left there takes the focus instead.
  const lines = useRef<HTMLDivElement>(null)
  const discount = useRef<HTMLDivElement>(null)
  const focusDiscount = { onSuccess: () => discount.current?.focus() }

  return (
    <div className="grid items-start gap-10 lg:grid-cols-[1fr_22rem]">
      <div ref={lines} tabIndex={-1} className="outline-none">
        {failed && <SomethingWentWrong />}
        <div className="divide-y divide-pine-100">
          {basket.quote.lines.map((line) => (
            <Line
              key={line.sku}
              line={line}
              quantity={quantityOf(line)}
              isBusy={setQuantity.isPending}
              onChange={(quantity) =>
                setQuantity.mutate(
                  { sku: line.sku, quantity },
                  { onSuccess: () => quantity === 0 && lines.current?.focus() },
                )
              }
            />
          ))}
        </div>
      </div>
      <Panel>
        <div className={asked && 'opacity-60'}>
          <Totals quote={basket.quote} caption="Order summary" />
        </div>
        <div ref={discount} tabIndex={-1} className="my-6 border-y border-pine-900/20 py-6 outline-none">
          {basket.code === null ? (
            <CodeForm
              refusal={refusal}
              isBusy={applyCode.isPending}
              onApply={(code) => applyCode.mutate(code, focusDiscount)}
            />
          ) : (
            <AppliedCode
              code={basket.code}
              refusal={basket.code_refused}
              isBusy={removeCode.isPending}
              onRemove={() => removeCode.mutate(undefined, focusDiscount)}
            />
          )}
        </div>
        <Link
          to="/checkout"
          className="block rounded-lg bg-pine-900 px-5 py-2.5 text-center font-semibold text-white hover:bg-pine-700"
        >
          Check out
        </Link>
      </Panel>
    </div>
  )
}

interface LineProps {
  line: QuoteLine
  /** How many to show: the line's own quantity, or the one asked for. */
  quantity: number
  isBusy: boolean
  onChange: (quantity: number) => void
}

function Line({ line, quantity, isBusy, onChange }: LineProps) {
  const nameId = useId()
  return (
    <div role="group" aria-labelledby={nameId} className="flex flex-wrap items-center gap-x-6 gap-y-3 py-5">
      <div className="flex-1 basis-52">
        <h2 id={nameId} className="font-semibold">
          {line.name}
        </h2>
        <p className="text-pine-700">
          {quantity} × {formatMoney(line.unit_cents)}
        </p>
      </div>
      <div className="flex gap-2">
        <Button look="quiet" aria-label="One fewer" isBusy={isBusy} onClick={() => onChange(quantity - 1)}>
          −
        </Button>
        <Button
          look="quiet"
          aria-label="One more"
          isBusy={isBusy}
          disabled={line.quantity >= 99}
          onClick={() => onChange(quantity + 1)}
        >
          +
        </Button>
        <Button look="quiet" isBusy={isBusy} onClick={() => onChange(0)}>
          Remove
        </Button>
      </div>
      <p className="w-20 text-right font-semibold tabular-nums">{formatMoney(line.unit_cents * quantity)}</p>
    </div>
  )
}

interface CodeFormProps {
  refusal: string | undefined
  isBusy: boolean
  onApply: (code: string) => void
}

function CodeForm({ refusal, isBusy, onApply }: CodeFormProps) {
  const [code, setCode] = useState('')
  const field = useRef<HTMLInputElement>(null)
  // Reads out why the code was refused, and is where to type another.
  useEffect(() => {
    if (refusal !== undefined) field.current?.focus()
  }, [refusal])

  function apply(event: FormEvent) {
    event.preventDefault()
    if (!isBusy) onApply(code)
  }

  return (
    <form noValidate onSubmit={apply} className="flex items-start gap-2">
      <TextField
        ref={field}
        label="Discount code"
        autoComplete="off"
        autoCapitalize="characters"
        className="min-w-0 flex-1"
        value={code}
        onChange={(event) => setCode(event.target.value)}
        error={refusal}
      />
      <Button type="submit" look="quiet" className="mt-6 py-2.5" isBusy={isBusy}>
        Apply
      </Button>
    </form>
  )
}

interface AppliedCodeProps {
  code: string
  refusal: Refusal | null
  isBusy: boolean
  onRemove: () => void
}

function AppliedCode({ code, refusal, isBusy, onRemove }: AppliedCodeProps) {
  return (
    <div className="flex flex-wrap items-center justify-between gap-2">
      {refusal ? <FieldError>{codeRefusal(refusal)}</FieldError> : <p>{code} applied.</p>}
      <Button look="quiet" isBusy={isBusy} onClick={onRemove}>
        Remove {code}
      </Button>
    </div>
  )
}

/** What is wrong with a code, or undefined when something else went wrong. */
function explainRefusal(error: Error): string | undefined {
  return error instanceof ApiError ? codeRefusal(error.body) : undefined
}

function codeRefusal(refusal: Refusal): string | undefined {
  switch (refusal.error) {
    case 'unknown_code':
      return `${refusal.code} is not a discount code.`
    case 'code_needs_more':
      return `${refusal.code} needs a subtotal of ${formatMoney(Number(refusal.min_subtotal_cents))} or more.`
    case 'bad_code':
      return 'Enter a discount code.'
  }
}
