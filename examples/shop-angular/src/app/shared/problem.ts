import { booleanAttribute, Component, input, output } from '@angular/core';
import { MatButton } from '@angular/material/button';
import { Loading } from './loading';

/** Says that the shop could not be reached, and offers to try again where that can help. */
@Component({
  selector: 'app-problem',
  imports: [Loading, MatButton],
  template: `
    <div role="alert">
      <p>Something went wrong. Try again in a moment.</p>
      @if (canRetry()) {
        <button matButton="tonal" type="button" (click)="retry.emit()">Try again</button>
        @if (retrying()) {
          <app-loading />
        }
      }
    </div>
  `,
  styles: `
    div {
      margin-block: 1rem;
      padding: 1rem 1.25rem;
      border-radius: var(--mat-sys-corner-medium);
      background: var(--mat-sys-error-container);
      color: var(--mat-sys-on-error-container);
    }

    p {
      margin: 0;
    }

    button {
      margin-block: 0.75rem 0.25rem;
    }
  `,
})
export class Problem {
  readonly canRetry = input(false, { transform: booleanAttribute });
  readonly retrying = input(false);
  readonly retry = output();
}
