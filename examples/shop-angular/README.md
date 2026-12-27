# Larkrise Coffee

The [shop](../shop/README.md) as an Angular single-page app: static files, in
front of the [checkout](../checkout/README.md)'s API at `/api` on the same
origin.

```sh
npm install
npm start          # http://localhost:4200, with /api from http://127.0.0.1:4001
npm test           # the pages in front of an API in memory, in jsdom (Vitest)
npm run lint
npm run build      # dist/shop-angular/browser
```

`API_URL` says where the API is for `npm start`, when it is not on this
machine's port 4001. The build is for any static host that answers an address
it has no file for with `index.html`.

| Here                                         | What it is                                                                      |
| -------------------------------------------- | ------------------------------------------------------------------------------- |
| `src/app/app.routes.ts`                      | The addresses. Each page is a chunk of its own, loaded when it is first opened. |
| `src/app/{catalogue,basket,checkout,orders}` | The pages, each with its tests beside it                                        |
| `src/app/basket/basket.ts`                   | This browser's basket, and every change to it                                   |
| `src/app/shared`                             | What the pages share                                                            |
| `src/styles.scss`                            | The theme: Angular Material's, in the shop's colours and type                   |
| `src/testing`                                | The API in memory, and how a test opens the shop                                |

The basket is the API's. The browser remembers only its number, in
`localStorage`, so every tab has the same basket and it outlives them all.
Changes to it are sent one at a time, and each answer is the whole basket. The
other tabs hear of it and load it again. A basket that another tab has paid
for leads to its order, and Pay pays only the total it shows.

Pages read the API with `httpResource`, and forms are signal forms. The app
has no zone.js: what changes on the page is a signal.
