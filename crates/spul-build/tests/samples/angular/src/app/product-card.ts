import { Component, computed, input } from "@angular/core";
import { useCart } from "@shop/cart";
import { money } from "@shop/money";
import { environment } from "../environment";

@Component({
  selector: "app-product-card",
  templateUrl: "./product-card.html",
  styleUrl: "./product-card.css",
})
export class ProductCard {
  readonly name = input.required<string>();
  readonly pence = input(0);

  protected readonly shop = environment.shop;
  protected readonly cart = useCart();
  protected readonly price = computed(() => money(this.pence()));
}
