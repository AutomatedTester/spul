# The shop in Vue

[The shop](../shop/README.md) as a single-page app in Vue 3, begun with
`create-vue`. It has no server of its own: it calls `/api` on its own origin,
where the services of [`examples/checkout`](../checkout/README.md) answer.

| Part | Here | What it is |
| --- | --- | --- |
| Pages | `src/views` | One for each route of `src/router`, each loaded when it is first opened, but for the catalogue |
| Components | `src/components` | What the pages are made of, with their styles |
| Data | `src/queries` | What is read from the API and how it is changed, kept by [Pinia Colada](https://pinia-colada.esm.dev) |
| API | `src/api` | A typed function for each call |
| State | `src/stores` | A Pinia store: which cart is this browser's, in `localStorage` |
| Tests | `src/**/__tests__` | Vitest and Testing Library in jsdom, with the API played by [MSW](https://mswjs.io) |

The checkout form is checked with vee-validate, on paying and then as each
mistake is put right.

## Working on it

It uses Yarn 4, which Corepack runs at the version `package.json` names.
Node.js 25 and later come without Corepack: `npm install -g corepack` first. It
is a project of its own, not one of the repository's npm workspaces. It works
the same on Linux, macOS and Windows.

```sh
corepack enable
yarn install
yarn dev          # http://localhost:5173, with /api sent to API_URL
yarn test:unit    # as files change; `yarn test:unit run` for once
yarn lint
yarn build        # checks the types, then writes dist/
yarn preview      # serves dist/, with /api sent to API_URL
```

`API_URL` is `http://127.0.0.1:4001` when it is not set: the port of the
checkout's cart service. Whatever serves `dist/` in production answers any
address that is not a file, or under `/api`, with `index.html`.
