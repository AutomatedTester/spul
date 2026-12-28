# This file is auto-generated from the current state of the database. Instead
# of editing this file, please use the migrations feature of Active Record to
# incrementally modify your database, and then regenerate this schema definition.
#
# This file is the source Rails uses to define your schema when running `bin/rails
# db:schema:load`. When creating a new database, `bin/rails db:schema:load` tends to
# be faster and is potentially less error prone than running all of your
# migrations from scratch. Old migrations may fail to apply correctly if those
# migrations use external dependencies or application code.
#
# It's strongly recommended that you check this file into your version control system.

ActiveRecord::Schema[8.1].define(version: 2026_12_25_094845) do
  # These are extensions that must be enabled in order to support this database
  enable_extension "pg_catalog.plpgsql"

  create_table "basket_items", force: :cascade do |t|
    t.bigint "basket_id", null: false
    t.bigint "product_id", null: false
    t.integer "quantity", null: false
    t.datetime "created_at", null: false
    t.datetime "updated_at", null: false
    t.index ["basket_id", "product_id"], name: "index_basket_items_on_basket_id_and_product_id", unique: true
    t.index ["product_id"], name: "index_basket_items_on_product_id"
    t.check_constraint "quantity >= 1 AND quantity <= 99", name: "quantity_is_in_range"
  end

  create_table "baskets", force: :cascade do |t|
    t.string "discount_code"
    t.datetime "created_at", null: false
    t.datetime "updated_at", null: false
  end

  create_table "cards", force: :cascade do |t|
    t.bigint "customer_id", null: false
    t.string "brand", null: false
    t.string "last4", limit: 4, null: false
    t.integer "expiry_month", null: false
    t.integer "expiry_year", null: false
    t.datetime "created_at", null: false
    t.datetime "updated_at", null: false
    t.index ["customer_id"], name: "index_cards_on_customer_id"
  end

  create_table "customers", force: :cascade do |t|
    t.string "name", null: false
    t.string "email", null: false
    t.datetime "created_at", null: false
    t.datetime "updated_at", null: false
    t.index ["email"], name: "index_customers_on_email", unique: true
  end

  create_table "discounts", force: :cascade do |t|
    t.string "code", null: false
    t.integer "minimum_subtotal_cents", default: 0, null: false
    t.integer "percent", null: false
    t.datetime "created_at", null: false
    t.datetime "updated_at", null: false
    t.index ["code", "minimum_subtotal_cents"], name: "index_discounts_on_code_and_minimum_subtotal_cents", unique: true
    t.check_constraint "percent >= 1 AND percent <= 100", name: "percent_is_a_percentage"
  end

  create_table "order_items", force: :cascade do |t|
    t.bigint "order_id", null: false
    t.bigint "product_id", null: false
    t.string "name", null: false
    t.integer "price_cents", null: false
    t.integer "quantity", null: false
    t.datetime "created_at", null: false
    t.datetime "updated_at", null: false
    t.index ["order_id"], name: "index_order_items_on_order_id"
    t.index ["product_id"], name: "index_order_items_on_product_id"
  end

  create_table "orders", force: :cascade do |t|
    t.integer "number", null: false
    t.bigint "customer_id", null: false
    t.bigint "basket_id", null: false
    t.string "delivery_name", null: false
    t.string "delivery_address", null: false
    t.string "delivery_town", null: false
    t.string "delivery_postcode", null: false
    t.string "card_brand", null: false
    t.string "card_last4", limit: 4, null: false
    t.integer "subtotal_cents", null: false
    t.string "discount_code"
    t.integer "discount_percent"
    t.integer "discount_cents", default: 0, null: false
    t.integer "vat_cents", null: false
    t.integer "total_cents", null: false
    t.datetime "placed_at", null: false
    t.datetime "receipt_sent_at"
    t.datetime "created_at", null: false
    t.datetime "updated_at", null: false
    t.index ["basket_id"], name: "index_orders_on_basket_id", unique: true
    t.index ["customer_id"], name: "index_orders_on_customer_id"
    t.index ["number"], name: "index_orders_on_number", unique: true
  end

  create_table "products", force: :cascade do |t|
    t.string "slug", null: false
    t.string "sku", null: false
    t.string "name", null: false
    t.text "description", null: false
    t.integer "price_cents", null: false
    t.datetime "created_at", null: false
    t.datetime "updated_at", null: false
    t.index ["sku"], name: "index_products_on_sku", unique: true
    t.index ["slug"], name: "index_products_on_slug", unique: true
    t.check_constraint "price_cents >= 0", name: "price_is_not_negative"
  end

  add_foreign_key "basket_items", "baskets"
  add_foreign_key "basket_items", "products"
  add_foreign_key "cards", "customers"
  add_foreign_key "order_items", "orders"
  add_foreign_key "order_items", "products"
  add_foreign_key "orders", "baskets"
  add_foreign_key "orders", "customers"
end
