class Order < ApplicationRecord
  FIRST_NUMBER = 1001

  belongs_to :customer
  belongs_to :basket
  has_many :items, -> { order(:id) }, class_name: "OrderItem", dependent: :destroy

  scope :receipt_overdue, -> { where(receipt_sent_at: nil, placed_at: 7.days.ago..3.hours.ago) }
  scope :newest_first, -> { order(number: :desc) }

  before_create :take_next_number
  after_create_commit -> { ReceiptJob.perform_later(self) }

  # Turns a checkout into an order.
  def self.place(checkout)
    create!(
      customer: checkout.customer,
      basket: checkout.basket,
      delivery_name: checkout.name,
      delivery_address: checkout.address,
      delivery_town: checkout.town,
      delivery_postcode: checkout.postcode,
      card_brand: checkout.card.brand,
      card_last4: checkout.card.last4,
      placed_at: Time.current,
      items: checkout.basket.items.map { |item| OrderItem.copy_of(item) },
      **amounts(checkout.basket.quote)
    )
  end

  def self.amounts(quote)
    {
      subtotal_cents: quote.subtotal_cents,
      discount_code: quote.discount_code,
      discount_percent: quote.discount_percent,
      discount_cents: quote.discount_cents,
      vat_cents: quote.vat_cents,
      total_cents: quote.total_cents
    }
  end
  private_class_method :amounts

  def to_param = number.to_s

  def receipt_sent? = receipt_sent_at.present?

  private
    # One order at a time, so that no number is left out or taken twice. The
    # lock goes with the transaction.
    def take_next_number
      self.class.connection.execute("LOCK TABLE orders IN SHARE ROW EXCLUSIVE MODE")
      self.number = (self.class.maximum(:number) || FIRST_NUMBER - 1) + 1
    end
end
