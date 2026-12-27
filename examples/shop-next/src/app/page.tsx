import Form from "next/form";
import Image from "next/image";
import Link from "next/link";
import { Suspense } from "react";

import { Loading, PageHeading } from "@/components/page";
import { SubmitButton } from "@/components/submit-button";
import { searchProducts } from "@/data/catalogue";
import { money } from "@/lib/format";

export default function CataloguePage({ searchParams }: PageProps<"/">) {
  return (
    <>
      <PageHeading>Catalogue</PageHeading>
      <Suspense fallback={<Loading>Fetching the catalogue…</Loading>}>
        <Catalogue searchParams={searchParams} />
      </Suspense>
    </>
  );
}

async function Catalogue({
  searchParams,
}: Pick<PageProps<"/">, "searchParams">) {
  const { q } = await searchParams;
  const query = (Array.isArray(q) ? q[0] : q)?.trim() ?? "";
  const products = await searchProducts(query);

  return (
    <>
      <Form action="/" role="search" className="mb-8 flex max-w-lg gap-3">
        <input
          // A new address is a new search, whatever was typed before.
          key={query}
          type="search"
          name="q"
          defaultValue={query}
          aria-label="Search products"
          placeholder="Beans, mugs, filters"
          className="min-w-0 flex-1 rounded-full border-2 border-cobalt/30 bg-white px-5 py-3"
        />
        <SubmitButton>Search</SubmitButton>
      </Form>

      {products.length === 0 ? (
        <p className="text-lg">No products match “{query}”.</p>
      ) : (
        <ul aria-label="Products" className="grid gap-6 sm:grid-cols-2">
          {products.map((product) => (
            <li
              key={product.id}
              className="group relative flex items-center gap-5 rounded-b-3xl border-t-[6px] border-cobalt bg-white p-5"
            >
              <Image
                src={`/products/${product.slug}.svg`}
                alt=""
                width={112}
                height={112}
                unoptimized
                className="transition-transform group-hover:-rotate-3 motion-reduce:transition-none"
              />
              <div>
                <Link
                  href={`/products/${product.slug}`}
                  className="font-display text-xl font-bold group-hover:text-cobalt after:absolute after:inset-0"
                >
                  {product.name}
                </Link>
                <p className="mt-1 text-lg tabular-nums">
                  {money(product.price)}
                </p>
              </div>
            </li>
          ))}
        </ul>
      )}
    </>
  );
}
