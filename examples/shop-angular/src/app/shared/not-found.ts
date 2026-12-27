import { Component } from '@angular/core';
import { MatButton } from '@angular/material/button';
import { RouterLink } from '@angular/router';

@Component({
  selector: 'app-not-found',
  imports: [MatButton, RouterLink],
  template: `
    <h1>Page not found</h1>
    <p>There is nothing at this address, or not any more.</p>
    <a matButton="tonal" routerLink="/">Go to the catalogue</a>
  `,
})
export class NotFound {}
