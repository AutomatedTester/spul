class Product < ApplicationRecord
  validates :slug, :sku, :name, :description, presence: true
  validates :price_cents, numericality: { only_integer: true, greater_than_or_equal_to: 0 }

  scope :in_catalogue_order, -> { order(:id) }

  # Each word has to be somewhere in the name or the description.
  scope :matching, ->(query) {
    query.to_s.split.reduce(all) do |products, word|
      products.where("products.name ILIKE :word OR products.description ILIKE :word", word: "%#{sanitize_sql_like(word)}%")
    end
  }

  def to_param = slug
end
