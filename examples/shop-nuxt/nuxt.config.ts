// https://nuxt.com/docs/api/configuration/nuxt-config
export default defineNuxtConfig({
  modules: ['@nuxt/ui', '@nuxt/eslint', '@nuxt/test-utils/module'],
  devtools: { enabled: true },

  app: {
    head: {
      htmlAttrs: { lang: 'en-GB' },
      titleTemplate: '%s · Second Crack',
      link: [{ rel: 'icon', type: 'image/svg+xml', href: '/favicon.svg' }],
      meta: [{ name: 'description', content: 'Small-batch coffee and honest kit.' }],
    },
  },
  css: ['~/assets/css/main.css'],
  ui: { fonts: false },
  runtimeConfig: {
    // NUXT_COOKIE_SECURE=true where the browser reaches the shop over HTTPS.
    cookieSecure: false,
    // NUXT_MAIL_URL: the mail provider. Without one, receipts go to the log.
    mailUrl: '',
  },
  compatibilityDate: '2026-12-01',
  eslint: { config: { stylistic: { commaDangle: 'always-multiline', braceStyle: '1tbs' } } },
  icon: { clientBundle: { scan: true }, serverBundle: 'local' },
})
