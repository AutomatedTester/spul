// The checkout of examples/checkout as fixed screens, for both apps.
import Foundation

struct Line { let name: String, quantity: Int, amount: String }
struct Card: Identifiable { let id: Int, name: String }

struct Checkout {
    var problem: String?
    var lines: [Line] = []
    var totals: [(String, String)] = []
    var code: String?
    var card: Int?
    var pay = "Pay £0.00"
    var order: Int?

    static let products = [("Mug", "£8.50"), ("Teapot", "£24.00"), ("Tea towel", "£6.00")]
    static let cards = [Card(id: 1, name: "Visa ending 4242, expires 04/29"), Card(id: 2, name: "Mastercard ending 4444, expired 01/24")]

    static let screens: [String: Checkout] = {
        let empty = Checkout()
        var cart = empty
        cart.lines = [Line(name: "Mug", quantity: 2, amount: "£17.00"), Line(name: "Teapot", quantity: 1, amount: "£24.00")]
        cart.totals = [("Subtotal", "£41.00"), ("VAT", "£8.20"), ("Total", "£49.20")]
        cart.pay = "Pay £49.20"
        var refused = cart
        refused.problem = "SPRING is not a discount code."
        var code = cart
        code.code = "TEA10"
        code.totals = [("Subtotal", "£41.00"), ("Discount TEA10 (10%)", "−£4.10"), ("VAT", "£7.38"), ("Total", "£44.28")]
        code.pay = "Pay £44.28"
        var chosen = code
        chosen.card = 1
        var expired = code
        expired.card = 2
        expired.problem = "Your Mastercard ending 4444 expired in 01/24. Choose another card."
        var paid = code
        paid.order = 1001
        return ["empty": empty, "cart": cart, "code refused": refused, "code applied": code,
                "card chosen": chosen, "card expired": expired, "confirmed": paid]
    }()
    static let shown = screens[ProcessInfo.processInfo.environment["SCREEN"] ?? "cart"]!
}
