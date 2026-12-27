import { Component, DOCUMENT, ElementRef, inject, signal, viewChild } from '@angular/core';
import { takeUntilDestroyed } from '@angular/core/rxjs-interop';
import { MatBadge } from '@angular/material/badge';
import { MatButton } from '@angular/material/button';
import { MatToolbar } from '@angular/material/toolbar';
import {
  NavigationEnd,
  NavigationError,
  Router,
  RouterLink,
  RouterLinkActive,
  RouterOutlet,
  UrlTree,
} from '@angular/router';
import { Basket } from './basket/basket';
import { Problem } from './shared/problem';

@Component({
  selector: 'app-root',
  imports: [MatBadge, MatButton, MatToolbar, Problem, RouterLink, RouterLinkActive, RouterOutlet],
  templateUrl: './app.html',
  styleUrl: './app.scss',
})
export class App {
  protected readonly basket = inject(Basket);
  private readonly router = inject(Router);
  private readonly location = inject(DOCUMENT).location;
  private readonly main = viewChild.required<ElementRef<HTMLElement>>('main');

  /** The first page's code could not be loaded, so there is nothing to show. */
  protected readonly failed = signal(false);

  constructor() {
    this.router.events.pipe(takeUntilDestroyed()).subscribe((event) => {
      if (event instanceof NavigationError) this.failed.set(!this.router.navigated);
      if (event instanceof NavigationEnd) this.arrived();
    });
  }

  protected loadAgain(): void {
    this.location.reload();
  }

  private arrived(): void {
    this.failed.set(false);
    // The first page keeps the browser's own focus. After that, a screen reader
    // is taken to each new page, as a full page load would.
    const { finalUrl, previousNavigation } = this.router.lastSuccessfulNavigation()!;
    const from = previousNavigation?.finalUrl;
    if (from && this.pathOf(from) !== this.pathOf(finalUrl!)) {
      this.main().nativeElement.focus({ preventScroll: true });
    }
  }

  /** An address without its query, so that a search does not count as a new page. */
  private pathOf(url: UrlTree): string {
    return this.router.serializeUrl(url).split(/[?#]/)[0];
  }
}
