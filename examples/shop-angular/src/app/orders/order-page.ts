import { DatePipe } from '@angular/common';
import { httpResource } from '@angular/common/http';
import { Component, computed, effect, inject, input } from '@angular/core';
import { MatCard, MatCardContent } from '@angular/material/card';
import { Router } from '@angular/router';
import { Loading } from '../shared/loading';
import { NotFound } from '../shared/not-found';
import { OrderSummary } from '../shared/order-summary';
import { PoundsPipe } from '../shared/pounds-pipe';
import { Problem } from '../shared/problem';
import { refusalOf } from '../shared/refusal';
import { ShopTitles } from '../shared/shop-titles';
import { Order } from './order';

@Component({
  selector: 'app-order-page',
  imports: [
    DatePipe,
    Loading,
    MatCard,
    MatCardContent,
    NotFound,
    OrderSummary,
    PoundsPipe,
    Problem,
  ],
  templateUrl: './order-page.html',
  styleUrl: './order-page.scss',
})
export class OrderPage {
  readonly number = input.required<string>();

  protected readonly order = httpResource(
    () => `/api/orders/${encodeURIComponent(this.number())}`,
    { parse: (body) => (body as { order: Order }).order },
  );
  protected readonly isUnknown = computed(() =>
    Boolean(refusalOf(this.order.error(), 'unknown_order')),
  );

  /** The order just paid for, when paying is what led here. Loading the page again forgets it. */
  private readonly justPlaced = (
    inject(Router).currentNavigation()?.extras.info as { justPlaced?: number } | undefined
  )?.justPlaced;
  protected readonly isNew = computed(() => this.number() === String(this.justPlaced));

  constructor() {
    const titles = inject(ShopTitles);
    effect(() => {
      if (this.order.hasValue()) titles.set(`Order ${this.order.value().number}`);
      if (this.isUnknown()) titles.set('Page not found');
    });
  }
}
