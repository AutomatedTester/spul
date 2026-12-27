// The cart service's calls to the pricing service. It reaches pricing
// through SPUL_SERVICE_PRICING_URL only (spec/services.md), so every call
// passes through Spul's world.

export interface Line {
  sku: string;
  quantity: number;
}

export interface Quote {
  lines: { sku: string; name: string; quantity: number; unit_cents: number; line_cents: number }[];
  subtotal_cents: number;
  discount: { code: string; percent: number; cents: number } | null;
  tax_cents: number;
  total_cents: number;
  currency: string;
}

/** A refusal from pricing: its status and body, passed on as they are. */
export interface Refusal {
  status: number;
  body: { error: string; [key: string]: unknown };
}

/** No product's name, description or slug is this long. */
const LONGEST = 1000;

export class PricingUnavailable extends Error {}

export class Pricing {
  readonly #base: string;
  constructor(base: string) {
    this.#base = base;
  }

  async #call(path: string, init?: RequestInit): Promise<{ status: number; body: any }> {
    let response: Response;
    try {
      response = await fetch(new URL(path, this.#base), init);
    } catch (error) {
      throw new PricingUnavailable(`pricing cannot be reached: ${(error as Error).message}`);
    }
    let body: unknown;
    try {
      body = await response.json();
    } catch {
      throw new PricingUnavailable(`pricing answered ${response.status} without JSON`);
    }
    if (response.status >= 500) throw new PricingUnavailable(`pricing answered ${response.status}`);
    return { status: response.status, body };
  }

  /** The catalogue, or the products `q` finds in it. */
  async products(q: string): Promise<unknown> {
    if (q.length > LONGEST) return { products: [] };
    const { status, body } = await this.#call(q === "" ? "/products" : `/products?${new URLSearchParams({ q })}`);
    if (status !== 200) throw new PricingUnavailable(`pricing answered ${status} for its products`);
    return body;
  }

  /** {product}, or pricing's refusal when it has none with that slug. */
  async product(slug: string): Promise<{ found: unknown } | { refused: Refusal }> {
    // Anything else is no slug, and could name another of pricing's paths.
    if (slug.length > LONGEST || !/^[a-z0-9-]+$/.test(slug)) return { refused: { status: 404, body: { error: "unknown_product", slug } } };
    const { status, body } = await this.#call(`/products/${slug}`);
    return status === 200 ? { found: body } : { refused: { status, body } };
  }

  /** The quote for `lines`, or pricing's refusal. */
  async quote(lines: Line[], code: string | null): Promise<{ quote: Quote } | { refused: Refusal }> {
    const request: { lines: Line[]; code?: string } = { lines };
    if (code !== null) request.code = code;
    const { status, body } = await this.#call("/quote", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(request),
    });
    return status === 200 ? { quote: body } : { refused: { status, body } };
  }
}
