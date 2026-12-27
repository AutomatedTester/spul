import { PiniaColada, useQueryCache } from '@pinia/colada'
import { userEvent } from '@testing-library/user-event'
import { render } from '@testing-library/vue'
import { createPinia } from 'pinia'
import { createMemoryHistory } from 'vue-router'
import App from '@/App.vue'
import { createShopRouter } from '@/router'

/** Opens the whole shop at an address, as a new tab does. */
export async function open(path: string) {
  const router = createShopRouter(createMemoryHistory())
  await router.push(path)
  const user = userEvent.setup()
  const pinia = createPinia()
  const page = render(App, { global: { plugins: [pinia, PiniaColada, router] } })
  return { ...page, router, user, queries: useQueryCache(pinia) }
}
