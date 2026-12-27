import { zodResolver } from '@hookform/resolvers/zod'
import { useQuery } from '@tanstack/react-query'
import { useForm } from 'react-hook-form'
import { useParams } from 'react-router'
import { z } from 'zod'
import { useAddToBasket } from '../api/basket'
import { isRefusal } from '../api/client'
import { productQuery } from '../api/products'
import type { Product } from '../api/types'
import { Button } from '../components/Button'
import { Alert, Loading, SomethingWentWrong } from '../components/Notice'
import { PageTitle } from '../components/Page'
import { TextField } from '../components/TextField'
import { formatMoney } from '../lib/format'
import { NotFound } from './NotFoundPage'

export function Component() {
  const { slug = '' } = useParams()
  const { data: product, error, refetch } = useQuery(productQuery(slug))

  if (product) return <ProductDetails key={product.sku} product={product} />
  if (isRefusal(error, 'unknown_product')) return <NotFound />
  return (
    <>
      <PageTitle>Product</PageTitle>
      {error ? <SomethingWentWrong onRetry={refetch} /> : <Loading />}
    </>
  )
}

function ProductDetails({ product }: { product: Product }) {
  return (
    <div className="grid gap-10 md:grid-cols-2">
      <img src={`/products/${product.slug}.svg`} alt="" className="w-full rounded-2xl bg-pine-100" />
      <div>
        <PageTitle>{product.name}</PageTitle>
        <p className="mb-4 text-2xl font-semibold">{formatMoney(product.unit_cents)}</p>
        <p className="mb-8 max-w-prose text-lg">{product.description}</p>
        <AddToBasket product={product} />
      </div>
    </div>
  )
}

const wholeNumber = 'Enter a quantity from 1 to 99.'
const schema = z.object({
  quantity: z.coerce.number<string>(wholeNumber).int(wholeNumber).min(1, wholeNumber).max(99, wholeNumber),
})

function AddToBasket({ product }: { product: Product }) {
  const { register, handleSubmit, formState } = useForm({
    resolver: zodResolver(schema),
    defaultValues: { quantity: '1' },
  })
  const add = useAddToBasket()

  return (
    <form noValidate onSubmit={handleSubmit(({ quantity }) => add.mutate({ sku: product.sku, quantity }))}>
      <TextField
        label="Quantity"
        type="number"
        min={1}
        max={99}
        inputMode="numeric"
        className="mb-4 w-28"
        error={formState.errors.quantity?.message}
        {...register('quantity')}
      />
      <Button type="submit" isBusy={add.isPending}>
        Add to basket
      </Button>
      <div className="mt-6">
        <div role="status">
          {add.isSuccess && (
            <p className="rounded-lg bg-honey/25 px-4 py-3">
              Added {add.variables.quantity} × {product.name} to your basket.
            </p>
          )}
        </div>
        {isRefusal(add.error, 'bad_quantity') ? (
          <Alert>A basket holds up to 99 of each product.</Alert>
        ) : (
          add.isError && <SomethingWentWrong />
        )}
      </div>
    </form>
  )
}
