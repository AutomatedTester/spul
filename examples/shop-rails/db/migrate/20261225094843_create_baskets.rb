class CreateBaskets < ActiveRecord::Migration[8.1]
  def change
    create_table :baskets do |t|
      t.string :discount_code
      t.timestamps
    end

    create_table :basket_items do |t|
      t.references :basket, null: false, foreign_key: true, index: false
      t.references :product, null: false, foreign_key: true
      t.integer :quantity, null: false
      t.timestamps

      t.index %i[basket_id product_id], unique: true
      t.check_constraint "quantity BETWEEN 1 AND 99", name: "quantity_is_in_range"
    end
  end
end
