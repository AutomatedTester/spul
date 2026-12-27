import type { Metadata } from "next";
import Image from "next/image";
import { notFound } from "next/navigation";
import { Suspense } from "react";

import { FreshOnVisit } from "@/components/fresh-on-visit";
import { Loading, PageHeading, Panel } from "@/components/page";
import { getProduct } from "@/data/catalogue";
import { money } from "@/lib/format";

import { AddToBasket } from "./add-to-basket";

type Props = PageProps<"/products/[slug]">;

export async function generateMetadata({ params }: Props): Promise<Metadata> {
  const product = await getProduct((await params).slug);
  return product
    ? { title: product.name, description: product.description }
    : { title: "Page not found" };
}

export default function ProductPage({ params }: Props) {
  return (
    <Suspense fallback={<Loading>Fetching the product…</Loading>}>
      <Product params={params} />
    </Suspense>
  );
}

async function Product({ params }: Pick<Props, "params">) {
  const product = await getProduct((await params).slug);
  if (!product) notFound();

  return (
    <div className="grid items-start gap-10 md:grid-cols-2">
      <Panel className="flex justify-center">
        <Image
          src={`/products/${product.slug}.svg`}
          alt=""
          width={320}
          height={320}
          unoptimized
        />
      </Panel>
      <div>
        <PageHeading>{product.name}</PageHeading>
        <p className="mb-6 text-lg">{product.description}</p>
        <p className="mb-8 font-display text-3xl font-bold tabular-nums">
          {money(product.price)}
        </p>
        <FreshOnVisit>
          <AddToBasket slug={product.slug} />
        </FreshOnVisit>
      </div>
    </div>
  );
}
