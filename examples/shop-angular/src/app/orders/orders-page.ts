import { DatePipe } from '@angular/common';
import { httpResource } from '@angular/common/http';
import { Component } from '@angular/core';
import { MatButton } from '@angular/material/button';
import { RouterLink } from '@angular/router';
import { Loading } from '../shared/loading';
import { PoundsPipe } from '../shared/pounds-pipe';
import { Problem } from '../shared/problem';
import { PlacedOrder } from './order';

@Component({
  selector: 'app-orders-page',
  imports: [DatePipe, Loading, MatButton, PoundsPipe, Problem, RouterLink],
  template: `
    <h1>Orders</h1>

    @if (orders.error()) {
      <app-problem canRetry [retrying]="orders.isLoading()" (retry)="orders.reload()" />
    } @else if (orders.value(); as placed) {
      <ul role="list" aria-label="Your orders">
        @for (order of placed; track order.number) {
          <li>
            <a [routerLink]="['/orders', order.number]">Order {{ order.number }}</a>
            <span class="when">{{ order.placed_at | date }}</span>
            <span>{{ order.total_cents | pounds }}</span>
          </li>
        } @empty {
          <li class="none">You have not ordered anything yet.</li>
        }
      </ul>
      @if (placed.length === 0) {
        <a matButton="tonal" routerLink="/">Find something to drink</a>
      }
    } @else {
      <app-loading />
    }
  `,
  styles: `
    ul {
      margin: 0 0 1.5rem;
      padding: 0;
      list-style: none;
    }

    li {
      display: grid;
      grid-template-columns: 1fr 1fr auto;
      gap: 1rem;
      padding: 1rem 0;
      border-bottom: 1px solid var(--mat-sys-outline-variant);
      font-variant-numeric: tabular-nums;
    }

    .when {
      color: var(--mat-sys-on-surface-variant);
    }

    .none {
      display: block;
      border: 0;
    }
  `,
})
export class OrdersPage {
  protected readonly orders = httpResource(() => '/api/orders', {
    parse: (body) => (body as { orders: PlacedOrder[] }).orders,
  });
}
