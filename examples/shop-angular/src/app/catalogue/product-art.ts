import { Component, input } from '@angular/core';

/** A drawing of a product. It says nothing its name does not. */
@Component({
  selector: 'app-product-art',
  template: `
    <svg viewBox="0 0 200 150" aria-hidden="true">
      @switch (sku()) {
        @case ('BEANS-250') {
          <path class="a" d="M66 34h68l8 90a8 8 0 0 1-8 8H66a8 8 0 0 1-8-8z" />
          <path class="b" d="M66 34l4-14h60l4 14z" />
          <ellipse class="c" cx="100" cy="88" rx="17" ry="23" transform="rotate(28 100 88)" />
          <path class="line" d="M90 107c4-14 16-22 20-38" />
        }
        @case ('MUG') {
          <path class="line thick" d="M132 60h12a16 16 0 0 1 0 40h-12" />
          <path class="a" d="M60 42h74v66a18 18 0 0 1-18 18H78a18 18 0 0 1-18-18z" />
          <path class="b" d="M56 36h82v10H56z" />
        }
        @case ('FILTERS-100') {
          <path class="c" d="M44 40h100l-34 82H78z" />
          <path class="a" d="M56 34h100l-34 82H90z" />
          <path class="line" d="M88 34l14 82M124 34l-14 82" />
        }
        @case ('GRINDER') {
          <path class="line thick" d="M100 38V20h40" />
          <circle class="c" cx="144" cy="20" r="8" />
          <path class="b" d="M76 38h48l8 24H68z" />
          <path class="a" d="M66 62h68v66a6 6 0 0 1-6 6H72a6 6 0 0 1-6-6z" />
          <path class="b" d="M80 92h40v24H80z" />
        }
        @default {
          <path class="a" d="M58 48h84v76H58z" />
          <path class="b" d="M52 34h96v18H52z" />
        }
      }
    </svg>
  `,
  styles: `
    :host {
      display: block;
      background: var(--mat-sys-primary-container);
    }

    svg {
      display: block;
      width: 100%;
    }

    .a {
      fill: var(--mat-sys-primary);
    }

    .b {
      fill: var(--mat-sys-tertiary);
    }

    .c {
      fill: var(--mat-sys-tertiary-container);
    }

    .line {
      fill: none;
      stroke: var(--mat-sys-primary-container);
      stroke-width: 3;
      stroke-linecap: round;
    }

    .thick {
      stroke: var(--mat-sys-primary);
      stroke-width: 9;
    }
  `,
})
export class ProductArt {
  readonly sku = input.required<string>();
}
