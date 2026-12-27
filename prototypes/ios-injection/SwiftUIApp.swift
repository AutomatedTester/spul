import SwiftUI

@main
struct CheckoutApp: App {
    @State private var paid = false

    var body: some Scene {
        WindowGroup {
            VStack {
                Text(paid ? "Paid" : "Your basket")
                Button("Pay") { paid = true }
            }
        }
    }
}
