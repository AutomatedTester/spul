import './assets/main.css'

import { createApp } from 'vue'
import { createPinia } from 'pinia'
import { PiniaColada } from '@pinia/colada'

import App from './App.vue'
import { createShopRouter } from './router'

const app = createApp(App)

app.use(createPinia())
app.use(PiniaColada)
app.use(createShopRouter())

app.mount('#app')
