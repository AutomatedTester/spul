import { httpResource } from '@angular/common/http';
import { Component, DestroyRef, inject, signal, viewChildren } from '@angular/core';
import { apply, form, FormField, FormRoot, required } from '@angular/forms/signals';
import { MatButton } from '@angular/material/button';
import { MatCard, MatCardContent } from '@angular/material/card';
import { MatError, MatFormField, MatLabel } from '@angular/material/form-field';
import { MatInput } from '@angular/material/input';
import { MatRadioButton, MatRadioGroup } from '@angular/material/radio';
import { Router, RouterLink } from '@angular/router';
import { Basket, BasketChanged, Delivery } from '../basket/basket';
import { Loading } from '../shared/loading';
import { OrderSummary } from '../shared/order-summary';
import { PoundsPipe } from '../shared/pounds-pipe';
import { Problem } from '../shared/problem';
import { refusalOf } from '../shared/refusal';
import { BAD_POSTCODE, deliverySchema, problemWith } from './delivery';

interface Card {
  id: number;
  brand: string;
  last4: string;
  /** As MM/YYYY. */
  expiry: string;
  expired: boolean;
}

interface Checkout {
  delivery: Delivery;
  card: number | null;
}

@Component({
  selector: 'app-checkout-page',
  imports: [
    FormField,
    FormRoot,
    Loading,
    MatButton,
    MatCard,
    MatCardContent,
    MatError,
    MatFormField,
    MatInput,
    MatLabel,
    MatRadioButton,
    MatRadioGroup,
    OrderSummary,
    PoundsPipe,
    Problem,
    RouterLink,
  ],
  templateUrl: './checkout-page.html',
  styleUrl: './checkout-page.scss',
})
export class CheckoutPage {
  protected readonly basket = inject(Basket);
  private readonly router = inject(Router);
  private readonly destroyed = inject(DestroyRef);

  protected readonly cards = httpResource(() => '/api/cards', {
    parse: (body) => (body as { cards: Card[] }).cards,
  });

  private readonly choices = viewChildren(MatRadioButton);

  /** Why nothing was paid. */
  protected readonly declined = signal('');
  protected readonly failed = signal(false);

  private readonly model = signal<Checkout>({
    delivery: { name: '', address: '', town: '', postcode: '' },
    card: null,
  });
  protected readonly checkout = form(
    this.model,
    (checkout) => {
      apply(checkout.delivery, deliverySchema);
      required(checkout.card, { message: 'Choose a card.' });
    },
    {
      submission: {
        action: async (checkout) => {
          const { card, delivery } = checkout().value();
          this.declined.set('');
          this.failed.set(false);
          try {
            const { order, forget } = await this.basket.checkOut(
              card!,
              tidy(delivery),
              this.basket.cart()?.quote.total_cents ?? 0,
            );
            try {
              // Someone who has gone elsewhere meanwhile is left there. Orders has it.
              if (!this.destroyed.destroyed) {
                await this.router.navigate(['/orders', order], {
                  replaceUrl: true,
                  info: { justPlaced: order },
                });
              }
            } finally {
              // Only now, so that this page never says the basket is empty on its way out.
              forget();
            }
            return undefined;
          } catch (error) {
            const wrong = refusalOf(error, 'bad_delivery')?.fields as (keyof Delivery)[];
            if (wrong) {
              return wrong.map((field) => ({
                kind: 'refused',
                message: problemWith(field, delivery[field]) ?? BAD_POSTCODE,
                fieldTree: checkout.delivery[field],
              }));
            }
            const expired = refusalOf(error, 'card_expired')?.card;
            if (error instanceof BasketChanged || refusalOf(error, 'cart_empty')) {
              this.declined.set('Your basket has changed. Check it, and pay again.');
            } else if (expired) {
              const { brand, last4, expiry } = expired;
              this.declined.set(
                `Your ${brand} ending ${last4} expired in ${expiry}. Choose another card.`,
              );
            } else {
              this.failed.set(true);
            }
            return undefined;
          }
        },
        onInvalid: (checkout) => {
          const first = checkout().errorSummary()[0]?.fieldTree;
          // A radio group cannot take the keyboard itself. Its first choice can.
          if (first === checkout.card) this.choices()[0]?.focus();
          else first?.().focusBoundControl();
        },
      },
    },
  );

  constructor() {
    this.basket.reload();
  }

  protected reload(): void {
    if (this.basket.error()) this.basket.reload();
    if (this.cards.error()) this.cards.reload();
  }
}

function tidy({ name, address, town, postcode }: Delivery): Delivery {
  return {
    name: name.trim(),
    address: address.trim(),
    town: town.trim(),
    postcode: postcode.trim().toUpperCase(),
  };
}
