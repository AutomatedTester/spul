import '@testing-library/jest-dom/vitest'
import { cleanup } from '@testing-library/react'
import { afterAll, afterEach, beforeAll } from 'vitest'
import { goOnline } from './openShop'
import { resetShop, server } from './server'

beforeAll(() => {
  // jsdom lays nothing out, so it has nothing to scroll.
  window.scrollTo = () => {}
  server.listen({ onUnhandledFrame: 'error' })
})

afterEach(() => {
  cleanup()
  server.resetHandlers()
  resetShop()
  localStorage.clear()
  goOnline(true)
})

afterAll(() => server.close())
