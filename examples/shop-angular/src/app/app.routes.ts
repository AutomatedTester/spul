import { Routes } from '@angular/router';

export const routes: Routes = [
  {
    path: '',
    pathMatch: 'full',
    loadComponent: () => import('./catalogue/catalogue-page').then((m) => m.CataloguePage),
    title: 'Catalogue',
  },
  {
    path: 'products/:slug',
    loadComponent: () => import('./catalogue/product-page').then((m) => m.ProductPage),
    title: 'Product',
  },
  {
    path: 'basket',
    loadComponent: () => import('./basket/basket-page').then((m) => m.BasketPage),
    title: 'Basket',
  },
  {
    path: 'checkout',
    loadComponent: () => import('./checkout/checkout-page').then((m) => m.CheckoutPage),
    title: 'Checkout',
  },
  {
    path: 'orders',
    loadComponent: () => import('./orders/orders-page').then((m) => m.OrdersPage),
    title: 'Orders',
  },
  {
    path: 'orders/:number',
    loadComponent: () => import('./orders/order-page').then((m) => m.OrderPage),
    title: 'Order',
  },
  {
    path: '**',
    loadComponent: () => import('./shared/not-found').then((m) => m.NotFound),
    title: 'Page not found',
  },
];
