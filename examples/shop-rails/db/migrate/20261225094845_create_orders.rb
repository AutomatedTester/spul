class CreateOrders < ActiveRecord::Migration[8.1]
  def change
    create_table :orders do |t|
      t.integer :number, null: false, index: { unique: true }
      t.references :customer, null: false, foreign_key: true
      # One basket, one order, however often its payment is submitted.
      t.references :basket, null: false, foreign_key: true, index: { unique: true }

      t.string :delivery_name, null: false
      t.string :delivery_address, null: false
      t.string :delivery_town, null: false
      t.string :delivery_postcode, null: false

      # The card and the prices as they were, whatever becomes of them.
      t.string :card_brand, null: false
      t.string :card_last4, null: false, limit: 4
      t.integer :subtotal_cents, null: false
      t.string :discount_code
      t.integer :discount_percent
      t.integer :discount_cents, null: false, default: 0
      t.integer :vat_cents, null: false
      t.integer :total_cents, null: false

      t.datetime :placed_at, null: false
      t.datetime :receipt_sent_at
      t.timestamps
    end

    create_table :order_items do |t|
      t.references :order, null: false, foreign_key: true
      t.references :product, null: false, foreign_key: true
      t.string :name, null: false
      t.integer :price_cents, null: false
      t.integer :quantity, null: false
      t.timestamps
    end
  end
end
