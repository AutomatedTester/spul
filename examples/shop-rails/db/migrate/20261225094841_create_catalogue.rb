class CreateCatalogue < ActiveRecord::Migration[8.1]
  def change
    create_table :products do |t|
      t.string :slug, null: false, index: { unique: true }
      t.string :sku, null: false, index: { unique: true }
      t.string :name, null: false
      t.text :description, null: false
      t.integer :price_cents, null: false
      t.timestamps

      t.check_constraint "price_cents >= 0", name: "price_is_not_negative"
    end

    create_table :discounts do |t|
      t.string :code, null: false
      t.integer :minimum_subtotal_cents, null: false, default: 0
      t.integer :percent, null: false
      t.timestamps

      t.index %i[code minimum_subtotal_cents], unique: true
      t.check_constraint "percent BETWEEN 1 AND 100", name: "percent_is_a_percentage"
    end
  end
end
