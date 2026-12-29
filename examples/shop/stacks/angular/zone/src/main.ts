import { provideHttpClient } from '@angular/common/http';
import { provideZoneChangeDetection } from '@angular/core';
import { bootstrapApplication } from '@angular/platform-browser';
import { Help } from './app/help';

bootstrapApplication(Help, {
  providers: [provideZoneChangeDetection({ eventCoalescing: true }), provideHttpClient()],
}).catch((error: unknown) => console.error(error));
