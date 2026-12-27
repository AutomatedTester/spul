import { fileURLToPath } from 'node:url'
import { defineVitestProject } from '@nuxt/test-utils/config'
import { defineConfig } from 'vitest/config'

export default defineConfig({
  test: {
    projects: [
      {
        // The server's own code, on a real Postgres that runs in the process.
        resolve: { alias: { '#shared': fileURLToPath(new URL('./shared', import.meta.url)) } },
        test: { name: 'unit', include: ['test/unit/*.test.ts'], environment: 'node' },
      },
      await defineVitestProject({
        // The pages, in Nuxt, with the server's answers made up.
        test: { name: 'nuxt', include: ['test/nuxt/*.test.ts'], environment: 'nuxt' },
      }),
    ],
  },
})
