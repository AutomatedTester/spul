# Slow Morning Coffee

The [shop](../shop/README.md) as a React single-page app: static files, in
front of the [checkout](../checkout/README.md)'s API at `/api` on the same
origin.

```sh
npm install
npm run dev        # http://localhost:5173, with /api from http://127.0.0.1:4001
npm test           # the pages against an API in memory, in jsdom
npm run build      # dist, for any static host that answers unknown addresses with index.html
```

`SHOP_API_URL` says where the API is when it is not on this machine's port
4001, for `npm run dev` and `npm run preview`.

| Here | What it is |
| --- | --- |
| `src/routes.tsx` | The addresses. Each page is a chunk of its own, loaded when it is first opened (React Router). |
| `src/pages` | A page each, with its tests beside it |
| `src/api` | What is asked of the API, and how long an answer is kept (TanStack Query) |
| `src/components` | What the pages share |
| `src/test` | The API in memory (MSW), and how a test opens the shop |

The basket is the API's. The browser remembers only its number, in
`localStorage`, so every tab has the same basket and it outlives them all.
Changes to it are sent one at a time, and the answer to each is the whole
basket. A new quantity is shown before that answer, and undone if it is
refused. After any failure the basket is asked for again, as the API may have
saved the change. A basket that another tab has paid for leads to its order.

Forms are React Hook Form with Zod, and the styles are Tailwind CSS.
