import { Component, input, output } from '@angular/core';
import { MatButton, MatIconButton } from '@angular/material/button';
import { MatIcon } from '@angular/material/icon';
import { ProductArt } from '../catalogue/product-art';
import { QuoteLine } from '../shared/order-summary';
import { PoundsPipe } from '../shared/pounds-pipe';
import { MAX_QUANTITY } from './basket';

@Component({
  selector: 'app-basket-line',
  imports: [MatButton, MatIcon, MatIconButton, PoundsPipe, ProductArt],
  template: `
    <div class="line" role="group" [attr.aria-label]="line().name">
      <app-product-art [sku]="line().sku" />
      <div class="what">
        <h2>{{ line().name }}</h2>
        <span class="each">{{ line().quantity }} × {{ line().unit_cents | pounds }}</span>
      </div>
      <span class="cost">{{ line().line_cents | pounds }}</span>
      <div class="change">
        <button matIconButton type="button" aria-label="One fewer" (click)="changeBy.emit(-1)">
          <mat-icon svgIcon="remove" />
        </button>
        <button
          matIconButton
          type="button"
          aria-label="One more"
          [disabled]="line().quantity >= max"
          (click)="changeBy.emit(1)"
        >
          <mat-icon svgIcon="add" />
        </button>
        <button matButton type="button" (click)="remove.emit()">Remove</button>
      </div>
    </div>
  `,
  styles: `
    .line {
      display: grid;
      grid-template-columns: 5.5rem 1fr auto;
      gap: 0.25rem 1rem;
      padding-block: 1.25rem;
      border-bottom: 1px solid var(--mat-sys-outline-variant);
    }

    app-product-art {
      grid-row: span 2;
      align-self: start;
      overflow: hidden;
      border-radius: var(--mat-sys-corner-medium);
    }

    h2 {
      margin: 0;
      font: var(--mat-sys-title-medium);
    }

    .each {
      color: var(--mat-sys-on-surface-variant);
    }

    .cost {
      font: var(--mat-sys-title-medium);
      font-variant-numeric: tabular-nums;
    }

    .change {
      display: flex;
      align-items: center;
      grid-column: 2 / -1;
      margin-left: -0.5rem;
    }
  `,
})
export class BasketLine {
  readonly line = input.required<QuoteLine>();
  readonly changeBy = output<number>();
  readonly remove = output();

  protected readonly max = MAX_QUANTITY;
}
