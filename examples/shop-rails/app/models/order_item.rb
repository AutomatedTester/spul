class OrderItem < ApplicationRecord
  belongs_to :order
  belongs_to :product

  # The name and the price as they were when it was bought.
  def self.copy_of(item) = new(item.slice(:product, :name, :price_cents, :quantity))

  def total_cents = quantity * price_cents
end
