class BasketItem < ApplicationRecord
  QUANTITIES = 1..99

  belongs_to :basket, touch: true
  belongs_to :product

  validates :quantity, numericality: { only_integer: true, in: QUANTITIES }

  delegate :name, :price_cents, to: :product

  def total_cents = quantity * price_cents
end
