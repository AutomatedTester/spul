import { httpResource } from '@angular/common/http';
import { Component, computed, inject, input, linkedSignal } from '@angular/core';
import { form, FormField, FormRoot } from '@angular/forms/signals';
import { MatButton } from '@angular/material/button';
import { MatCard, MatCardContent } from '@angular/material/card';
import { MatFormField, MatLabel, MatPrefix } from '@angular/material/form-field';
import { MatIcon } from '@angular/material/icon';
import { MatInput } from '@angular/material/input';
import { Router, RouterLink } from '@angular/router';
import { Loading } from '../shared/loading';
import { PoundsPipe } from '../shared/pounds-pipe';
import { Problem } from '../shared/problem';
import { Product } from './product';
import { ProductArt } from './product-art';

@Component({
  selector: 'app-catalogue-page',
  imports: [
    FormField,
    FormRoot,
    Loading,
    MatButton,
    MatCard,
    MatCardContent,
    MatFormField,
    MatIcon,
    MatInput,
    MatLabel,
    MatPrefix,
    PoundsPipe,
    Problem,
    ProductArt,
    RouterLink,
  ],
  templateUrl: './catalogue-page.html',
  styleUrl: './catalogue-page.scss',
})
export class CataloguePage {
  private readonly router = inject(Router);

  /** What is searched for, from the address. */
  readonly q = input('', {
    // The router gives an array when the address has several.
    transform: (q?: string | string[]) => [q ?? ''].flat()[0].trim(),
  });

  private readonly query = computed((): Record<string, string> => {
    const q = this.q();
    return q ? { q } : {};
  });

  protected readonly found = httpResource(() => ({ url: '/api/products', params: this.query() }), {
    parse: (body) => (body as { products: Product[] }).products,
  });

  /** What was found, or what the last search did until this one has an answer. */
  protected readonly products = linkedSignal<Product[] | undefined, Product[] | undefined>({
    source: () => (this.found.hasValue() ? this.found.value() : undefined),
    computation: (products, last) => products ?? last?.value,
  });

  private readonly typed = linkedSignal(() => ({ text: this.q() }));
  protected readonly search = form(this.typed, {
    submission: {
      action: async (search) => {
        const q = search.text().value().trim() || undefined;
        await this.router.navigate(['/'], { queryParams: { q } });
      },
    },
  });
}
