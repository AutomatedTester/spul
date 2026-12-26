// @live spul-daemon: what is described here is found through a real Spul daemon.
// The shop's pages, described by meaning (../README.md). Every locator is a
// role and an accessible name, so the suite reads like what a person sees,
// and says nothing of the framework that drew it.
import type { Element, Scope, Session } from "../../../client/ts/src/index.ts";

/** What a person types to have an order delivered. */
export interface Delivery {
  name: string;
  address: string;
  town: string;
  postcode: string;
}

export class Shop {
  readonly session: Session;
  readonly #url: string;
  constructor(session: Session, url: string) {
    this.session = session;
    this.#url = url;
  }

  get #app(): Scope { return this.session.app; }

  /** Opens an address of the shop directly, as a bookmark does. */
  async visit(path: string): Promise<void> {
    await this.session.open(new URL(path, this.#url).href);
  }

  heading(name: string): Element { return this.#app.heading(name); }
  /** What a person reads somewhere on the page. */
  says(text: string): Element { return this.#app.role("text", text); }
  /** What an alert tells them. */
  problem(text: string): Element { return this.#app.alert().role("text", text); }
  /** What the page reports has been done. */
  done(text: string): Element { return this.#app.status().role("text", text); }

  menu(page: "Catalogue" | "Basket" | "Orders"): Element { return this.#app.navigation("Shop").link(page); }

  products(): Element { return this.#app.list("Products"); }
  product(name: string): Element { return this.products().link(name); }
  search(): Element { return this.#app.searchbox("Search products"); }
  startSearch(): Element { return this.#app.button("Search"); }

  quantity(): Element { return this.#app.role("spinbutton", "Quantity"); }
  addToBasket(): Element { return this.#app.button("Add to basket"); }

  /** A product's line in the basket. */
  line(product: string): Element { return this.#app.role("group", product); }
  oneMore(product: string): Element { return this.line(product).button("One more"); }
  oneFewer(product: string): Element { return this.line(product).button("One fewer"); }
  remove(product: string): Element { return this.line(product).button("Remove"); }
  /** A row of the order summary, as "Total £35.10". */
  total(row: string): Element { return this.#app.table("Order summary").row(row); }

  code(): Element { return this.#app.textbox("Discount code"); }
  applyCode(): Element { return this.#app.button("Apply"); }
  removeCode(code: string): Element { return this.#app.button(`Remove ${code}`); }

  checkOut(): Element { return this.#app.link("Check out"); }
  field(name: "Full name" | "Address" | "Town or city" | "Postcode"): Element { return this.#app.textbox(name); }
  /** A saved card, as "Visa ending 4242, expires 12/2030". */
  card(label: string): Element { return this.#app.role("radio", label); }
  pay(amount: string): Element { return this.#app.button(`Pay ${amount}`); }

  order(number: number): Element { return this.#app.link(`Order ${number}`); }

  /** Puts `quantity` of a product in the basket, from the catalogue. */
  async buy(product: string, quantity = 1): Promise<void> {
    await this.menu("Catalogue").tap();
    await this.product(product).tap();
    if (quantity !== 1) await this.quantity().type(String(quantity));
    await this.addToBasket().tap();
  }

  async deliverTo(to: Delivery): Promise<void> {
    await this.field("Full name").type(to.name);
    await this.field("Address").type(to.address);
    await this.field("Town or city").type(to.town);
    await this.field("Postcode").type(to.postcode);
  }
}
