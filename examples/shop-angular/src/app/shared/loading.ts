import { Component } from '@angular/core';
import { MatProgressBar } from '@angular/material/progress-bar';

@Component({
  selector: 'app-loading',
  imports: [MatProgressBar],
  template: `<mat-progress-bar mode="indeterminate" aria-label="Loading" />`,
  styles: `
    // A page that is quick to load does not flash it.
    :host {
      display: block;
      animation: appear 0s 300ms backwards;
    }

    @keyframes appear {
      from {
        visibility: hidden;
      }
    }
  `,
})
export class Loading {}
