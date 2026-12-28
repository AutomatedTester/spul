class Card < ApplicationRecord
  belongs_to :customer

  validates :brand, presence: true
  validates :last4, format: /\A\d{4}\z/
  validates :expiry_month, inclusion: 1..12

  # A card works until the end of the month on it.
  def expired? = Time.current.after?(Time.utc(expiry_year, expiry_month).end_of_month)

  def expiry = format("%02d/%d", expiry_month, expiry_year)
  def name = "#{brand} ending #{last4}"
end
