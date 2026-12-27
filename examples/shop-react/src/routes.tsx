import type { RouteObject } from 'react-router'
import { Layout } from './components/Layout'
import { Loading, SomethingWentWrong } from './components/Notice'
import { NotFound } from './pages/NotFoundPage'

// Each page is a chunk of its own, loaded when it is first opened.
export const routes: RouteObject[] = [
  {
    element: <Layout />,
    children: [
      {
        // Within the layout, so a page that breaks leaves the menu in place. A
        // new version of the shop takes the old one's chunks away, and loading
        // the page again gets the new ones.
        errorElement: <SomethingWentWrong onRetry={() => window.location.reload()} />,
        hydrateFallbackElement: <Loading />,
        children: [
          { index: true, lazy: () => import('./pages/CataloguePage') },
          { path: 'products/:slug', lazy: () => import('./pages/ProductPage') },
          { path: 'basket', lazy: () => import('./pages/BasketPage') },
          { path: 'checkout', lazy: () => import('./pages/CheckoutPage') },
          { path: 'orders', lazy: () => import('./pages/OrdersPage') },
          { path: 'orders/:number', lazy: () => import('./pages/OrderPage') },
          { path: '*', element: <NotFound /> },
        ],
      },
    ],
  },
]
