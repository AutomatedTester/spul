class CreateCustomers < ActiveRecord::Migration[8.1]
  def change
    create_table :customers do |t|
      t.string :name, null: false
      t.string :email, null: false, index: { unique: true }
      t.timestamps
    end

    create_table :cards do |t|
      t.references :customer, null: false, foreign_key: true
      t.string :brand, null: false
      t.string :last4, null: false, limit: 4
      t.integer :expiry_month, null: false
      t.integer :expiry_year, null: false
      t.timestamps
    end
  end
end
