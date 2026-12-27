# What the shop cannot open without. Safe to run again: `bin/rails db:seed`.

[
  { slug: "house-blend-beans", sku: "BEANS-250", name: "House blend beans, 250 g", price_cents: 8_50,
    description: "Chocolate and hazelnut, roasted in small batches every Tuesday." },
  { slug: "enamel-mug", sku: "MUG", name: "Enamel mug", price_cents: 12_00,
    description: "Holds 350 ml, survives a campfire, and chips with character." },
  { slug: "paper-filters", sku: "FILTERS-100", name: "Paper filters, pack of 100", price_cents: 4_50,
    description: "Unbleached cones for one to four cups." },
  { slug: "hand-grinder", sku: "GRINDER", name: "Hand grinder", price_cents: 39_95,
    description: "Steel burrs, eighteen settings, and no batteries." }
].each do |product|
  Product.find_or_initialize_by(sku: product[:sku]).update!(product)
end

[
  { code: "WELCOME10", minimum_subtotal_cents: 0, percent: 10 },
  { code: "BULK", minimum_subtotal_cents: 50_00, percent: 5 },
  { code: "BULK", minimum_subtotal_cents: 100_00, percent: 10 }
].each do |discount|
  Discount.find_or_initialize_by(discount.slice(:code, :minimum_subtotal_cents)).update!(discount)
end

sam = Customer.find_or_create_by!(email: "sam@example.com") { |customer| customer.name = "Sam Taylor" }

[
  { brand: "Visa", last4: "4242", expiry_month: 12, expiry_year: 2030 },
  { brand: "Mastercard", last4: "4444", expiry_month: 8, expiry_year: 2028 },
  { brand: "Visa", last4: "0005", expiry_month: 11, expiry_year: 2025 }
].each do |card|
  sam.cards.find_or_create_by!(card)
end
