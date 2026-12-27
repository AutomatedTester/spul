module CheckoutTestHelper
  DELIVERY = { name: "Sam Taylor", address: "12 Candlemaker Row", town: "Edinburgh", postcode: "EH1 2QE" }.freeze

  def checkout_for(basket, card: cards(:visa), **delivery)
    Checkout.new(basket:, customer: customers(:sam), card_id: card&.id, agreed_total_cents: basket.quote.total_cents, **DELIVERY, **delivery)
  end
end
