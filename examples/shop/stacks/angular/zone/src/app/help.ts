import { AsyncPipe } from '@angular/common';
import { ChangeDetectionStrategy, Component, inject } from '@angular/core';
import { FormControl, ReactiveFormsModule } from '@angular/forms';
import { debounceTime, distinctUntilChanged, startWith, switchMap } from 'rxjs';
import { type Answer, Answers } from './answers';

/** How long a person has to stop typing before the answers are searched. */
const PAUSE_MS = 300;
/** How long a thank-you stays. */
const THANKS_MS = 5_000;

@Component({
  selector: 'app-help',
  imports: [AsyncPipe, ReactiveFormsModule],
  templateUrl: './help.html',
  changeDetection: ChangeDetectionStrategy.Default,
})
export class Help {
  private readonly answers = inject(Answers);

  protected readonly search = new FormControl('', { nonNullable: true });
  protected readonly answers$ = this.search.valueChanges.pipe(
    debounceTime(PAUSE_MS),
    startWith(''),
    distinctUntilChanged(),
    switchMap((words) => this.answers.find(words)),
  );

  // Plain fields: zone.js tells Angular when they may have changed.
  protected open = '';
  protected thanks = '';

  protected toggle(answer: Answer): void {
    this.open = this.open === answer.question ? '' : answer.question;
  }

  protected thank(): void {
    this.thanks = 'Thank you for telling us.';
    setTimeout(() => (this.thanks = ''), THANKS_MS);
  }
}
