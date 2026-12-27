import type { App } from "vue";
import { cart } from "@/cart";

export default {
  install(app: App) {
    app.use(cart);
  },
};
