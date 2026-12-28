# A tier of a discount code: what it takes off from a subtotal upwards.
class Discount < ApplicationRecord
  validates :code, presence: true
  validates :percent, inclusion: 1..100

  normalizes :code, with: ->(code) { code.strip.upcase }

  scope :reached_by, ->(subtotal_cents) { where(minimum_subtotal_cents: ..subtotal_cents) }

  # The best tier of a code that a subtotal reaches.
  def self.for(code, subtotal_cents)
    where(code:).reached_by(subtotal_cents).order(minimum_subtotal_cents: :desc).first
  end

  # What a subtotal has to come to before a code takes anything off.
  def self.minimum_for(code)
    where(code:).minimum(:minimum_subtotal_cents)
  end
end
