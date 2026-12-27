import { nextTick } from 'vue'
import { createRouter, createWebHistory, type RouterHistory } from 'vue-router'
import CatalogueView from '@/views/CatalogueView.vue'

declare module 'vue-router' {
  interface RouteMeta {
    title: string
  }
}

export function createShopRouter(
  history: RouterHistory = createWebHistory(import.meta.env.BASE_URL),
) {
  const router = createRouter({
    history,
    routes: [
      {
        path: '/',
        name: 'catalogue',
        component: CatalogueView,
        meta: { title: 'Catalogue' },
      },
      {
        path: '/products/:slug',
        name: 'product',
        component: () => import('@/views/ProductView.vue'),
        props: true,
        meta: { title: 'Product' },
      },
      {
        path: '/basket',
        name: 'basket',
        component: () => import('@/views/BasketView.vue'),
        meta: { title: 'Basket' },
      },
      {
        path: '/checkout',
        name: 'checkout',
        component: () => import('@/views/CheckoutView.vue'),
        meta: { title: 'Checkout' },
      },
      {
        path: '/orders',
        name: 'orders',
        component: () => import('@/views/OrdersView.vue'),
        meta: { title: 'Orders' },
      },
      {
        path: '/orders/:number(\\d+)',
        name: 'order',
        component: () => import('@/views/OrderView.vue'),
        props: true,
        meta: { title: 'Order' },
      },
      {
        path: '/:path(.*)*',
        name: 'not-found',
        component: () => import('@/views/NotFoundView.vue'),
        meta: { title: 'Page not found' },
      },
    ],
    scrollBehavior(to, from, saved) {
      if (saved) return saved
      if (to.path !== from.path) return { top: 0 }
    },
  })

  router.afterEach(async (to, from, failure) => {
    if (failure || (to.path === from.path && from.matched.length > 0)) return
    document.title = `${to.meta.title} · Fieldcup Coffee`
    // The first page keeps the browser's own focus. After that, a screen reader
    // is taken to the new page, as a full page load would.
    if (from.matched.length === 0) return
    await nextTick()
    document.querySelector<HTMLElement>('main')?.focus({ preventScroll: true })
  })

  // The page's script could not be had: the connection is down, or a new version
  // of the shop has replaced it. Asking the server for the page settles which.
  router.onError((_error, to, from) => {
    if (from.matched.length > 0) window.location.assign(router.resolve(to).href)
  })

  return router
}
