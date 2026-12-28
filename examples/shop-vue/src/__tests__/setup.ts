import '@testing-library/jest-dom/vitest'
import { cleanup } from '@testing-library/vue'
import { afterAll, afterEach, beforeAll, beforeEach, vi } from 'vitest'
import { api, server } from './api'

beforeAll(() => server.listen({ onUnhandledFrame: 'error' }))

beforeEach(() => {
  api.reset()
  localStorage.clear()
  // jsdom draws nothing, so it cannot scroll.
  vi.spyOn(window, 'scrollTo').mockImplementation(() => {})
})

afterEach(() => {
  cleanup()
  server.resetHandlers()
  server.events.removeAllListeners()
  vi.restoreAllMocks()
})

afterAll(() => server.close())
