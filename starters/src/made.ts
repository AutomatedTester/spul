/**
 * Makes a project, up to three times. A starter downloads all it needs, and a
 * server that is busy for a moment is no news of Spul, which has not run yet.
 * What Spul does is never tried again.
 */
export function made<T>(make: (attempt: number) => T): T {
  for (let attempt = 1; ; attempt++) {
    try {
      return make(attempt);
    } catch (e) {
      if (attempt === 3) throw e;
      console.log(`\n${String(e)}\nMaking the project again, from nothing.`);
    }
  }
}
