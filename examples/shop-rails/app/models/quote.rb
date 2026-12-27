# What a basket comes to, in whole pence: the discount comes off the subtotal,
# and VAT goes on what is left.
class Quote
  VAT_PERCENT = 20

  attr_reader :subtotal_cents, :discount

  def initialize(subtotal_cents:, discount: nil)
    @subtotal_cents = subtotal_cents
    @discount = discount
  end

  def discount_code = discount&.code
  def discount_percent = discount&.percent
  def discount_cents = discount ? percentage(subtotal_cents, discount.percent) : 0
  def vat_cents = percentage(net_cents, VAT_PERCENT)
  def total_cents = net_cents + vat_cents

  private
    def net_cents = subtotal_cents - discount_cents

    # Rounds half up, without leaving whole numbers.
    def percentage(cents, percent) = (cents * percent + 50) / 100
end
