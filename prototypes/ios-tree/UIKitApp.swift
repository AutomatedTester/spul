import UIKit

@main
class AppDelegate: UIResponder, UIApplicationDelegate {}

@objc(SceneDelegate)
class SceneDelegate: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?
    func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options: UIScene.ConnectionOptions) {
        let screen = Checkout.shown.order == nil ? Cart() : Confirmation()
        screen.title = "Checkout"
        window = UIWindow(windowScene: scene as! UIWindowScene)
        window!.rootViewController = UINavigationController(rootViewController: screen)
        window!.makeKeyAndVisible()
    }
}

private func text(_ s: String) -> UILabel {
    let label = UILabel()
    label.text = s
    label.numberOfLines = 0
    return label
}
private func button(_ title: String, image: String? = nil) -> UIButton {
    let b = UIButton(type: .system)
    if let image { b.setImage(UIImage(systemName: image), for: .normal); b.accessibilityLabel = title } else { b.setTitle(title, for: .normal) }
    b.setContentHuggingPriority(.required, for: .horizontal)
    return b
}

class Cart: UITableViewController {
    struct Row { var views: [UIView]; var chosen: Bool? }
    var sections: [(String?, [Row])] = []

    init() { super.init(style: .insetGrouped) }
    required init?(coder: NSCoder) { fatalError() }

    override func viewDidLoad() {
        super.viewDidLoad()
        let shop = Checkout.shown
        if let problem = shop.problem { sections.append((nil, [Row(views: [text(problem)])])) }
        sections.append(("Products", Checkout.products.map { Row(views: [text("\($0.0), \($0.1)"), button("Add \($0.0)")]) }))
        var cart = shop.lines.map { Row(views: [text("\($0.quantity) × \($0.name)"), text($0.amount), button("Remove one \($0.name)", image: "minus")]) }
        if cart.isEmpty { cart = [Row(views: [text("Your cart is empty.")])] }
        sections.append(("Your cart", cart + shop.totals.map { Row(views: [text($0.0), text($0.1)]) }))
        if let code = shop.code {
            sections.append(("Discount code", [Row(views: [text("\(code) applied."), button("Remove code \(code)")])]))
        } else {
            let field = UITextField()
            field.placeholder = "Discount code"
            field.borderStyle = .roundedRect
            sections.append(("Discount code", [Row(views: [field, button("Apply code")])]))
        }
        let pay = button(shop.pay)
        pay.isEnabled = shop.card != nil
        sections.append(("Payment", Checkout.cards.map { Row(views: [text($0.name)], chosen: $0.id == shop.card) } + [Row(views: [pay])]))
    }
    override func numberOfSections(in t: UITableView) -> Int { sections.count }
    override func tableView(_ t: UITableView, numberOfRowsInSection s: Int) -> Int { sections[s].1.count }
    override func tableView(_ t: UITableView, titleForHeaderInSection s: Int) -> String? { sections[s].0 }
    override func tableView(_ t: UITableView, cellForRowAt at: IndexPath) -> UITableViewCell {
        let row = sections[at.section].1[at.row], cell = UITableViewCell()
        let stack = UIStackView(arrangedSubviews: row.views)
        stack.spacing = 8
        stack.translatesAutoresizingMaskIntoConstraints = false
        cell.contentView.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.leadingAnchor.constraint(equalTo: cell.contentView.layoutMarginsGuide.leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: cell.contentView.layoutMarginsGuide.trailingAnchor),
            stack.topAnchor.constraint(equalTo: cell.contentView.layoutMarginsGuide.topAnchor),
            stack.bottomAnchor.constraint(equalTo: cell.contentView.layoutMarginsGuide.bottomAnchor)])
        if row.chosen == true { cell.accessoryType = .checkmark; cell.accessibilityTraits.insert(.selected) }
        return cell
    }
}

class Confirmation: UIViewController {
    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        let paid = UIImageView(image: UIImage(systemName: "checkmark.circle"))
        paid.isAccessibilityElement = true
        paid.accessibilityLabel = "Paid"
        paid.contentMode = .center
        let heading = text("Order \(Checkout.shown.order!) confirmed")
        heading.font = .preferredFont(forTextStyle: .title2)
        heading.accessibilityTraits.insert(.header)
        let receipt = UISwitch()
        receipt.isOn = true
        receipt.accessibilityLabel = "Email me a receipt"
        let stack = UIStackView(arrangedSubviews: [paid, heading, text("You paid £44.28 with your Visa ending 4242."),
                                                   UIStackView(arrangedSubviews: [text("Email me a receipt"), receipt]), button("Start a new order")])
        stack.axis = .vertical
        stack.spacing = 12
        stack.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.leadingAnchor.constraint(equalTo: view.layoutMarginsGuide.leadingAnchor),
            stack.trailingAnchor.constraint(equalTo: view.layoutMarginsGuide.trailingAnchor),
            stack.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor, constant: 20)])
    }
}
