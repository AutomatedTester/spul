import { zodResolver } from '@hookform/resolvers/zod'
import { useQuery } from '@tanstack/react-query'
import { useForm } from 'react-hook-form'
import { useNavigate } from 'react-router'
import { z } from 'zod'
import { useBasket, useCheckout } from '../api/basket'
import { isRefusal } from '../api/client'
import { cardsQuery } from '../api/orders'
import type { Basket, Card, Delivery } from '../api/types'
import { Button } from '../components/Button'
import { EmptyBasket } from '../components/EmptyBasket'
import { Alert, Loading, SomethingWentWrong } from '../components/Notice'
import { PageTitle, Panel } from '../components/Page'
import { FieldError, TextField } from '../components/TextField'
import { Totals } from '../components/Totals'
import { formatMoney } from '../lib/format'

export function Component() {
  const { basket, isError, refetch } = useBasket()
  const cards = useQuery(cardsQuery)
  const checkout = useCheckout()
  const navigate = useNavigate()
  // Paying ends the basket, here or in another tab, before the order is on
  // screen. Until then the form stays, with the basket that it is for.
  const isPaying = checkout.isPending || checkout.isSuccess
  const shown = isPaying ? checkout.variables.basket : basket

  function pay(basket: Basket, payment: Payment) {
    checkout.mutate(
      { basket, ...payment },
      {
        // Going back from the order must not lead to paying for it again. If
        // the customer has left this page, they stay where they went.
        onSuccess: (number) => navigate(`/orders/${number}`, { replace: true, state: { justPlaced: true } }),
      },
    )
  }

  function retry() {
    if (isError) void refetch()
    if (cards.isError) void cards.refetch()
  }

  return (
    <>
      <PageTitle>Checkout</PageTitle>
      {shown === null || shown?.quote.lines.length === 0 ? (
        <EmptyBasket />
      ) : shown && cards.data ? (
        <CheckoutForm
          basket={shown}
          cards={cards.data}
          problem={checkout.error}
          isPaying={isPaying}
          onPay={(payment) => pay(shown, payment)}
        />
      ) : isError || cards.isError ? (
        <SomethingWentWrong onRetry={retry} />
      ) : (
        <Loading />
      )}
    </>
  )
}

interface Payment {
  delivery: Delivery
  card: number
}

const required = (message: string) => z.string().trim().min(1, message)

const schema = z.object({
  delivery: z.object({
    name: required('Enter your full name.'),
    address: required('Enter your address.'),
    town: required('Enter your town or city.'),
    postcode: required('Enter your postcode.').refine(
      (value) => value === '' || /^[A-Z]{1,2}\d[A-Z\d]?\s*\d[A-Z]{2}$/i.test(value),
      'Enter a full UK postcode, such as EH1 1YZ.',
    ),
  }),
  card: z.string('Choose a card.').min(1, 'Choose a card.'),
})

interface CheckoutFormProps {
  basket: Basket
  cards: Card[]
  problem: Error | null
  isPaying: boolean
  onPay: (payment: Payment) => void
}

function CheckoutForm({ basket, cards, problem, isPaying, onPay }: CheckoutFormProps) {
  const { register, handleSubmit, formState } = useForm({
    resolver: zodResolver(schema),
    defaultValues: { delivery: { name: '', address: '', town: '', postcode: '' }, card: '' },
  })
  const { errors } = formState
  const pay = handleSubmit(({ delivery, card }) => onPay({ delivery, card: Number(card) }))

  return (
    <form noValidate onSubmit={pay} className="grid items-start gap-10 lg:grid-cols-[1fr_22rem]">
      <div className="space-y-10">
        <fieldset className="grid gap-4 sm:grid-cols-2">
          <legend className="mb-4 text-xl font-bold">Where it goes</legend>
          <TextField
            label="Full name"
            autoComplete="name"
            className="sm:col-span-2"
            error={errors.delivery?.name?.message}
            {...register('delivery.name')}
          />
          <TextField
            label="Address"
            autoComplete="street-address"
            className="sm:col-span-2"
            error={errors.delivery?.address?.message}
            {...register('delivery.address')}
          />
          <TextField
            label="Town or city"
            autoComplete="address-level2"
            error={errors.delivery?.town?.message}
            {...register('delivery.town')}
          />
          <TextField
            label="Postcode"
            autoComplete="postal-code"
            error={errors.delivery?.postcode?.message}
            {...register('delivery.postcode')}
          />
        </fieldset>
        <fieldset aria-describedby={errors.card ? 'card-error' : undefined}>
          <legend className="mb-4 text-xl font-bold">How you pay</legend>
          <div className="space-y-2">
            {cards.map((card) => (
              <label
                key={card.id}
                className="flex cursor-pointer items-center gap-3 rounded-lg border border-pine-900/20 px-4 py-3 has-checked:border-pine-900 has-checked:bg-pine-50"
              >
                <input type="radio" value={card.id} className="size-4 accent-pine-900" {...register('card')} />
                {card.brand} ending {card.last4}, {card.expired ? 'expired' : 'expires'} {card.expiry}
              </label>
            ))}
          </div>
          {errors.card && <FieldError id="card-error">{errors.card.message}</FieldError>}
        </fieldset>
      </div>
      <Panel>
        <Totals quote={basket.quote} caption="Order summary" />
        <div className="mt-6 space-y-4">
          {problem && <PaymentProblem error={problem} />}
          <Button type="submit" className="w-full" isBusy={isPaying}>
            Pay {formatMoney(basket.quote.total_cents)}
          </Button>
        </div>
      </Panel>
    </form>
  )
}

function PaymentProblem({ error }: { error: Error }) {
  if (!isRefusal(error, 'card_expired')) return <SomethingWentWrong />
  const card = error.body.card as Pick<Card, 'brand' | 'last4' | 'expiry'>
  return (
    <Alert>
      Your {card.brand} ending {card.last4} expired in {card.expiry}. Choose another card.
    </Alert>
  )
}
