/** A request the shop understands and says no to, and why. */
export class Refusal extends Error {
  readonly status: number
  readonly details: { reason: string, [detail: string]: unknown }

  constructor(status: number, details: { reason: string, [detail: string]: unknown }) {
    super(details.reason)
    this.name = 'Refusal'
    this.status = status
    this.details = details
  }
}
