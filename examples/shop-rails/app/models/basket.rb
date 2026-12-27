class Basket < ApplicationRecord
  has_many :items, -> { order(:id) }, class_name: "BasketItem", dependent: :destroy
  has_one :order, dependent: :restrict_with_exception

  normalizes :discount_code, with: ->(code) { code.strip.upcase.presence }

  validate :discount_code_applies, if: :discount_code_changed?

  scope :unpaid, -> { where.missing(:order) }

  # Adds to what is there of the product already. The item it gives back has
  # errors if it was not added.
  def add(product, quantity)
    added = BasketItem.new(basket: self, product:, quantity:)
    return added if added.invalid?

    with_lock do
      items.find_or_initialize_by(product:).tap do |item|
        item.quantity = item.quantity.to_i + added.quantity
        item.save
      end
    end
  end

  def quote = Quote.new(subtotal_cents:, discount:)
  def subtotal_cents = items.includes(:product).sum(&:total_cents)

  # What the code that was applied takes off. Nothing, while the subtotal is
  # below what the code needs.
  def discount = Discount.for(discount_code_in_database, subtotal_cents)

  def quantity = items.sum(:quantity)

  private
    def discount_code_applies
      return unless discount_code

      minimum = Discount.minimum_for(discount_code)
      if minimum.nil?
        errors.add(:discount_code, :unknown)
      elsif subtotal_cents < minimum
        errors.add(:discount_code, :not_reached, minimum: Pounds.format(minimum))
      end
    end
end
