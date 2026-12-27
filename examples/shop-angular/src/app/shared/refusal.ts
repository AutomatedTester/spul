import { HttpErrorResponse } from '@angular/common/http';

/** What the API answers when it will not do something: which rule, and what about it. */
export interface Refusal {
  error: string;
  code?: string;
  min_subtotal_cents?: number;
  order?: number;
  fields?: string[];
  card?: { brand: string; last4: string; expiry: string };
}

/** Whether the API answered, and said no. */
export function isRefusal(error: unknown): boolean {
  return error instanceof HttpErrorResponse && typeof error.error?.error === 'string';
}

/** The API's refusal in `error`, when it is one of `rules`. */
export function refusalOf(error: unknown, ...rules: string[]): Refusal | undefined {
  if (!isRefusal(error)) return undefined;
  const refusal = (error as HttpErrorResponse).error as Refusal;
  return rules.includes(refusal.error) ? refusal : undefined;
}
