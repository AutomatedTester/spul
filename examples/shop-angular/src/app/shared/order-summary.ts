import { Component, input } from '@angular/core';
import { PoundsPipe } from './pounds-pipe';

export interface QuoteLine {
  sku: string;
  name: string;
  quantity: number;
  unit_cents: number;
  line_cents: number;
}

/** What some lines cost, as the API works it out. */
export interface Quote {
  lines: QuoteLine[];
  subtotal_cents: number;
  discount: { code: string; percent: number; cents: number } | null;
  tax_cents: number;
  total_cents: number;
}

@Component({
  selector: 'app-order-summary',
  imports: [PoundsPipe],
  template: `
    <table aria-label="Order summary">
      <tbody>
        <tr>
          <th scope="row">Subtotal</th>
          <td>{{ quote().subtotal_cents | pounds }}</td>
        </tr>
        @if (quote().discount; as discount) {
          <tr>
            <th scope="row">Discount {{ discount.code }} ({{ discount.percent }}%)</th>
            <td>−{{ discount.cents | pounds }}</td>
          </tr>
        }
        <tr>
          <th scope="row">VAT</th>
          <td>{{ quote().tax_cents | pounds }}</td>
        </tr>
        <tr class="total">
          <th scope="row">Total</th>
          <td>{{ quote().total_cents | pounds }}</td>
        </tr>
      </tbody>
    </table>
  `,
  styles: `
    table {
      width: 100%;
      border-collapse: collapse;
      font-variant-numeric: tabular-nums;
    }

    th {
      padding: 0.375rem 0;
      font-weight: 400;
      text-align: start;
    }

    td {
      text-align: end;
      white-space: nowrap;
    }

    .total > * {
      padding-top: 0.75rem;
      border-top: 1px solid var(--mat-sys-outline-variant);
      font: var(--mat-sys-title-large);
    }
  `,
})
export class OrderSummary {
  readonly quote = input.required<Quote>();
}
