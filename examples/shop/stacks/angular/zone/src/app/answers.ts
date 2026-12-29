import { HttpClient } from '@angular/common/http';
import { Injectable, inject } from '@angular/core';
import { map, type Observable } from 'rxjs';

export interface Answer {
  question: string;
  text: string;
}

@Injectable({ providedIn: 'root' })
export class Answers {
  private readonly http = inject(HttpClient);

  find(words: string): Observable<Answer[]> {
    const wanted = words.trim().toLowerCase();
    return this.http
      .get<Answer[]>('answers.json')
      .pipe(map((all) => all.filter((a) => `${a.question} ${a.text}`.toLowerCase().includes(wanted))));
  }
}
