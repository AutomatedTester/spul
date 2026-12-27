# The delivery form and the card, up to the order they become.
class Checkout
  include ActiveModel::Model
  include ActiveModel::Attributes
  include ActiveModel::Attributes::Normalization

  POSTCODE = /\A[A-Z]{1,2}\d[A-Z\d]? \d[A-Z]{2}\z/

  attr_accessor :basket, :customer

  attribute :name, :string
  attribute :address, :string
  attribute :town, :string
  attribute :postcode, :string
  attribute :card_id, :integer
  # The total that was on screen when it was agreed to.
  attribute :agreed_total_cents, :integer

  normalizes :name, :address, :town, with: ->(text) { text.squish }
  # As it is written on an envelope, however it was typed.
  normalizes :postcode, with: ->(postcode) { postcode.upcase.delete(" ").sub(/(?=\d[A-Z]{2}\z)/, " ") }

  validates :name, :address, :town, :postcode, presence: true
  validates :postcode, format: { with: POSTCODE, allow_blank: true }
  validates :card, presence: true
  validate :card_has_not_expired, if: :card
  validate :total_is_the_agreed_one

  def card = customer.cards.find_by(id: card_id)

  # The order, or nil if there is something to put right first. A basket that
  # was paid for already, by a second tap or in another tab, gives the order it
  # became.
  def place
    basket.with_lock { basket.order || (Order.place(self) if valid?) }
  end

  private
    def card_has_not_expired
      errors.add(:base, :card_expired, card: card.name, expiry: card.expiry) if card.expired?
    end

    # The basket may have changed in another tab.
    def total_is_the_agreed_one
      errors.add(:base, :total_changed) if agreed_total_cents != basket.quote.total_cents
    end
end
