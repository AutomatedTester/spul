import type { ApplicationConfig } from "@angular/core";
import { provideCart } from "@shop/cart";

const config: ApplicationConfig = { providers: [provideCart()] };
export default config;
