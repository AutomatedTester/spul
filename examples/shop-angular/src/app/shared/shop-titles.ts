import { inject, Service } from '@angular/core';
import { Title } from '@angular/platform-browser';
import { RouterStateSnapshot, TitleStrategy } from '@angular/router';

/** Each page's title, with the shop's name after it. */
@Service()
export class ShopTitles extends TitleStrategy {
  private readonly title = inject(Title);

  override updateTitle(snapshot: RouterStateSnapshot): void {
    this.set(this.buildTitle(snapshot) ?? 'Shop');
  }

  /** For a page whose title is in what it loads. */
  set(page: string): void {
    this.title.setTitle(`${page} · Larkrise Coffee`);
  }
}
