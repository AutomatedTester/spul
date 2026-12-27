// The checkout's web client, described by meaning. Every locator is a role
// and an accessible name, so the suite reads like what a person sees.
import type { Element, Session } from "../../../client/ts/src/index.ts";

export class Checkout {
  readonly session: Session;
  constructor(session: Session) {
    this.session = session;
  }

  title(): Element { return this.session.app.heading("Checkout"); }

  products(): Element { return this.session.app.list("Products"); }
  /** The button that adds one more of a product. */
  add(product: string): Element { return this.products().button(`Add ${product}`); }

  cart(): Element { return this.session.app.list("Cart"); }
  /** A line of the cart, as "2 × Enamel mug, £24.00". */
  line(text: string): Element { return this.cart().role("listitem", text); }
  removeOne(product: string): Element { return this.cart().button(`Remove one ${product}`); }
  empty(): Element { return this.session.app.role("text", "Your cart is empty."); }

  /** A line of the totals, as "Total £25.92". */
  total(text: string): Element { return this.session.app.list("Totals").role("listitem", text); }

  code(): Element { return this.session.app.textbox("Discount code"); }
  applyCode(): Element { return this.session.app.button("Apply code"); }
  removeCode(code: string): Element { return this.session.app.button(`Remove code ${code}`); }

  /** A saved card, as "Visa ending 4242, expires 12/2030". */
  card(label: string): Element { return this.session.app.role("radio", label); }
  pay(amount: string): Element { return this.session.app.button(`Pay ${amount}`); }

  problem(text: string): Element { return this.session.app.alert(text); }
  confirmed(order: number): Element { return this.session.app.heading(`Order ${order} confirmed`); }
  newOrder(): Element { return this.session.app.button("Start a new order"); }
  note(text: string): Element { return this.session.app.role("text", text); }
}
