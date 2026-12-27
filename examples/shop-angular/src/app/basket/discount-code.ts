import { Component, computed, inject, input, output, signal } from '@angular/core';
import { form, FormField, FormRoot } from '@angular/forms/signals';
import { MatButton } from '@angular/material/button';
import { MatError, MatFormField, MatLabel } from '@angular/material/form-field';
import { MatInput } from '@angular/material/input';
import { pounds } from '../shared/pounds-pipe';
import { Problem } from '../shared/problem';
import { Refusal, refusalOf } from '../shared/refusal';
import { Basket, Cart } from './basket';

/** Why a discount code takes nothing off. */
export function whyRefused(refusal: Refusal, code: string): string {
  const name = refusal.code ?? code;
  return refusal.min_subtotal_cents === undefined
    ? `${name} is not a discount code.`
    : `${name} needs a subtotal of ${pounds(refusal.min_subtotal_cents)} or more.`;
}

@Component({
  selector: 'app-discount-code',
  imports: [FormField, FormRoot, MatButton, MatError, MatFormField, MatInput, MatLabel, Problem],
  template: `
    <!-- Always here, so that a screen reader hears what is put in it. -->
    <p role="status">{{ outcome() }}</p>
    @if (cart().code; as code) {
      <div>
        <button matButton type="button" (click)="remove()">Remove {{ code }}</button>
      </div>
    } @else {
      <form [formRoot]="discount">
        <mat-form-field>
          <mat-label>Discount code</mat-label>
          <input
            matInput
            autocomplete="off"
            autocapitalize="characters"
            spellcheck="false"
            [formField]="discount.code"
          />
          @for (error of discount.code().errors(); track error.kind) {
            <mat-error>{{ error.message }}</mat-error>
          }
        </mat-form-field>
        <button
          matButton="outlined"
          type="submit"
          [disabled]="discount().submitting()"
          disabledInteractive
        >
          Apply
        </button>
      </form>
    }
    @if (failed()) {
      <app-problem />
    }
  `,
  styles: `
    p {
      margin: 0;
    }

    form {
      display: flex;
      align-items: flex-start;
      justify-content: space-between;
      gap: 0.75rem;
    }

    div button {
      margin-left: -0.75rem;
    }

    mat-form-field {
      flex: 1;
      min-width: 0;
    }

    form button {
      margin-top: 0.5rem;
    }
  `,
})
export class DiscountCode {
  private readonly basket = inject(Basket);

  readonly cart = input.required<Cart>();

  /** The code was put on or taken off, and with it what had the keyboard. */
  readonly changed = output();

  protected readonly outcome = computed(() => {
    const { code, code_refused } = this.cart();
    if (!code) return '';
    return code_refused ? whyRefused(code_refused, code) : `${code} applied.`;
  });
  protected readonly failed = signal(false);

  private readonly typed = signal({ code: '' });
  protected readonly discount = form(this.typed, {
    submission: {
      // The same code can be asked for again: the basket may have what it needs by now.
      ignoreValidators: 'all',
      action: async (discount) => {
        const code = discount.code().value().trim().toUpperCase();
        this.failed.set(false);
        // Not a rule of the field: an empty box is only a mistake once Apply is pressed.
        if (!code) {
          const message = 'Enter a discount code.';
          return { kind: 'missing', message, fieldTree: discount.code };
        }
        try {
          await this.basket.applyCode(code);
          discount().reset({ code: '' });
          this.changed.emit();
          return undefined;
        } catch (error) {
          const refusal = refusalOf(error, 'unknown_code', 'code_needs_more', 'bad_code');
          if (refusal) {
            const message = whyRefused(refusal, code);
            return { kind: 'refused', message, fieldTree: discount.code };
          }
          this.failed.set(true);
          return undefined;
        }
      },
    },
  });

  protected async remove(): Promise<void> {
    this.failed.set(false);
    try {
      await this.basket.removeCode();
      this.changed.emit();
    } catch {
      this.failed.set(true);
    }
  }
}
