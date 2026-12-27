import { formatCurrency } from '@angular/common';
import { Pipe, PipeTransform } from '@angular/core';

/** Whole pence as pounds, such as £1,234.50. */
export function pounds(pence: number): string {
  return formatCurrency(pence / 100, 'en-GB', '£', 'GBP', '1.2-2');
}

@Pipe({ name: 'pounds' })
export class PoundsPipe implements PipeTransform {
  transform = pounds;
}
