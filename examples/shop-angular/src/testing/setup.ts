import '@testing-library/jest-dom/vitest';
import { afterEach, vi } from 'vitest';

// Dates are read in UTC, so nobody's own time zone may show. Here it is late in the day.
vi.stubEnv('TZ', 'Asia/Tokyo');

afterEach(() => localStorage.clear());
