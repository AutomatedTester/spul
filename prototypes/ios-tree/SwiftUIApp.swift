import SwiftUI

@main
struct CheckoutApp: App {
    var body: some Scene { WindowGroup { NavigationStack { Screen(shop: Checkout.shown).navigationTitle("Checkout") } } }
}

struct Screen: View {
    let shop: Checkout
    @State private var code = ""
    @State private var card = Checkout.shown.card
    @State private var receipt = true

    var body: some View {
        if let order = shop.order {
            VStack(spacing: 12) {
                Image(systemName: "checkmark.circle").accessibilityLabel("Paid")
                Text("Order \(String(order)) confirmed").font(.title2).accessibilityAddTraits(.isHeader)
                Text("You paid £44.28 with your Visa ending 4242.")
                Toggle("Email me a receipt", isOn: $receipt)
                Button("Start a new order") {}
            }.padding()
        } else {
            Form {
                if let problem = shop.problem { Label(problem, systemImage: "exclamationmark.triangle") }
                Section("Products") {
                    ForEach(Checkout.products, id: \.0) { product in
                        HStack {
                            Text("\(product.0), \(product.1)")
                            Spacer()
                            Button("Add \(product.0)") {}.buttonStyle(.borderless)
                        }
                    }
                }
                Section("Your cart") {
                    if shop.lines.isEmpty { Text("Your cart is empty.") }
                    ForEach(shop.lines, id: \.name) { line in
                        HStack {
                            Text("\(line.quantity) × \(line.name)")
                            Spacer()
                            Text(line.amount)
                            Button("Remove one \(line.name)", systemImage: "minus") {}.labelStyle(.iconOnly).buttonStyle(.borderless)
                        }
                    }
                    ForEach(shop.totals, id: \.0) { total in LabeledContent(total.0, value: total.1) }
                }
                Section("Discount code") {
                    if let applied = shop.code {
                        Text("\(applied) applied.")
                        Button("Remove code \(applied)") {}
                    } else {
                        TextField("Discount code", text: $code)
                        Button("Apply code") {}
                    }
                }
                Section("Payment") {
                    Picker("Pay with", selection: $card) {
                        ForEach(Checkout.cards) { Text($0.name).tag(Optional($0.id)) }
                    }.pickerStyle(.inline)
                    Button(shop.pay) {}.disabled(card == nil)
                }
            }
        }
    }
}
