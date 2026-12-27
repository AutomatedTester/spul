import { httpResource } from '@angular/common/http';
import { Component, computed, effect, inject, input, linkedSignal, signal } from '@angular/core';
import { form, FormField, FormRoot, max, min, required, validate } from '@angular/forms/signals';
import { MatButton } from '@angular/material/button';
import { MatError, MatFormField, MatLabel } from '@angular/material/form-field';
import { MatInput } from '@angular/material/input';
import { Basket, MAX_QUANTITY } from '../basket/basket';
import { Loading } from '../shared/loading';
import { NotFound } from '../shared/not-found';
import { PoundsPipe } from '../shared/pounds-pipe';
import { Problem } from '../shared/problem';
import { refusalOf } from '../shared/refusal';
import { ShopTitles } from '../shared/shop-titles';
import { Product } from './product';
import { ProductArt } from './product-art';

const BAD_QUANTITY = `Choose a quantity from 1 to ${MAX_QUANTITY}.`;

@Component({
  selector: 'app-product-page',
  imports: [
    FormField,
    FormRoot,
    Loading,
    MatButton,
    MatError,
    MatFormField,
    MatInput,
    MatLabel,
    NotFound,
    PoundsPipe,
    Problem,
    ProductArt,
  ],
  templateUrl: './product-page.html',
  styleUrl: './product-page.scss',
})
export class ProductPage {
  private readonly basket = inject(Basket);

  readonly slug = input.required<string>();

  protected readonly product = httpResource(
    () => `/api/products/${encodeURIComponent(this.slug())}`,
    { parse: (body) => (body as { product: Product }).product },
  );
  protected readonly isUnknown = computed(() =>
    Boolean(refusalOf(this.product.error(), 'unknown_product')),
  );

  /** What was last put in the basket from here. */
  protected readonly added = signal('');
  protected readonly full = signal(false);
  protected readonly failed = signal(false);
  protected readonly max = MAX_QUANTITY;

  private readonly wanted = linkedSignal<{ quantity: number | null }>(() => {
    this.slug();
    return { quantity: 1 };
  });
  protected readonly order = form(
    this.wanted,
    (order) => {
      required(order.quantity, { message: BAD_QUANTITY });
      min(order.quantity, 1, { message: BAD_QUANTITY });
      max(order.quantity, MAX_QUANTITY, { message: BAD_QUANTITY });
      validate(order.quantity, ({ value }) =>
        Number.isInteger(value() ?? 1) ? undefined : { kind: 'whole', message: BAD_QUANTITY },
      );
    },
    {
      submission: {
        action: async (order) => {
          const product = this.product.value();
          const quantity = order.quantity().value();
          if (!product || quantity === null) return undefined;
          this.added.set('');
          this.full.set(false);
          this.failed.set(false);
          try {
            await this.basket.add(product.sku, quantity);
            this.added.set(`Added ${quantity} × ${product.name} to your basket.`);
            return undefined;
          } catch (error) {
            if (refusalOf(error, 'bad_quantity')) {
              this.full.set(true);
            } else {
              this.failed.set(true);
            }
            return undefined;
          }
        },
        onInvalid: () => this.added.set(''),
      },
    },
  );

  constructor() {
    const titles = inject(ShopTitles);
    effect(() => {
      if (this.product.hasValue()) titles.set(this.product.value().name);
      if (this.isUnknown()) titles.set('Page not found');
    });
  }
}
