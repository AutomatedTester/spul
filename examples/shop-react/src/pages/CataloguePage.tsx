import { useQuery } from '@tanstack/react-query'
import { useLayoutEffect, useRef } from 'react'
import { Form, Link, useSearchParams } from 'react-router'
import { productsQuery } from '../api/products'
import type { Product } from '../api/types'
import { Button } from '../components/Button'
import { Loading, SomethingWentWrong } from '../components/Notice'
import { PageTitle } from '../components/Page'
import { formatMoney } from '../lib/format'

export function Component() {
  const [params] = useSearchParams()
  const search = params.get('q')?.trim() ?? ''
  const { data: products, isError, isPlaceholderData, refetch } = useQuery(productsQuery(search))

  // Going back puts the old words back, before the products they found are seen.
  const searchBox = useRef<HTMLInputElement>(null)
  useLayoutEffect(() => {
    if (searchBox.current) searchBox.current.value = search
  }, [search])

  return (
    <>
      <PageTitle>Catalogue</PageTitle>
      <Form action="/" role="search" className="mb-8 flex max-w-md gap-2">
        <input
          ref={searchBox}
          type="search"
          name="q"
          defaultValue={search}
          aria-label="Search products"
          placeholder="Beans, mugs, filters…"
          className="min-w-0 flex-1 rounded-lg border border-pine-900/30 px-3 py-2"
        />
        <Button type="submit">Search</Button>
      </Form>
      {products && !(isPlaceholderData && products.length === 0) ? (
        <div className={isPlaceholderData ? 'opacity-60' : undefined}>
          <Products products={products} search={search} />
        </div>
      ) : isError ? (
        <SomethingWentWrong onRetry={refetch} />
      ) : (
        <Loading />
      )}
    </>
  )
}

function Products({ products, search }: { products: Product[]; search: string }) {
  if (products.length === 0) return <p>No products match “{search}”.</p>
  return (
    <ul aria-label="Products" className="grid gap-6 sm:grid-cols-2 lg:grid-cols-4">
      {products.map((product) => (
        <li key={product.sku} className="group relative">
          <img
            src={`/products/${product.slug}.svg`}
            alt=""
            className="mb-3 aspect-5/4 w-full rounded-2xl bg-pine-100 transition-colors group-hover:bg-honey/30"
          />
          <Link to={`/products/${product.slug}`} className="font-semibold after:absolute after:inset-0">
            {product.name}
          </Link>
          <p className="text-pine-700">{formatMoney(product.unit_cents)}</p>
        </li>
      ))}
    </ul>
  )
}
