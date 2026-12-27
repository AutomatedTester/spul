import {
  afterNextRender,
  Component,
  ElementRef,
  inject,
  Injector,
  signal,
  viewChild,
} from '@angular/core';
import { MatButton } from '@angular/material/button';
import { MatCard, MatCardContent } from '@angular/material/card';
import { RouterLink } from '@angular/router';
import { Loading } from '../shared/loading';
import { OrderSummary } from '../shared/order-summary';
import { Problem } from '../shared/problem';
import { Basket } from './basket';
import { BasketLine } from './basket-line';
import { DiscountCode } from './discount-code';

@Component({
  selector: 'app-basket-page',
  imports: [
    BasketLine,
    DiscountCode,
    Loading,
    MatButton,
    MatCard,
    MatCardContent,
    OrderSummary,
    Problem,
    RouterLink,
  ],
  templateUrl: './basket-page.html',
  styleUrl: './basket-page.scss',
})
export class BasketPage {
  protected readonly basket = inject(Basket);
  protected readonly failed = signal(false);

  private readonly injector = inject(Injector);
  private readonly heading = viewChild.required<ElementRef<HTMLElement>>('heading');

  constructor() {
    this.basket.reload();
  }

  /** What was pressed may be gone, with the line or the code it was for. */
  protected keepPlace(): void {
    const settle = () => {
      const heading = this.heading().nativeElement;
      if (heading.ownerDocument.activeElement === heading.ownerDocument.body) heading.focus();
    };
    afterNextRender(settle, { injector: this.injector });
  }

  protected async change(change: Promise<void>): Promise<void> {
    this.failed.set(false);
    try {
      await change;
      this.keepPlace();
    } catch {
      this.failed.set(true);
    }
  }
}
