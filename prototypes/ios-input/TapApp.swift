// Things to touch, with nothing of Spul in them. Each writes down that it was
// touched, and at what time by the app's own clock. SCREEN is uikit or swiftui.
import SwiftUI
import UIKit

private let env = ProcessInfo.processInfo.environment
private let notes = env["NOTES"].flatMap { fopen($0, "a") }
private let began = ProcessInfo.processInfo.systemUptime

func note(_ name: String, _ more: [String: Any] = [:]) {
    let line = more.merging(["case": name, "at": ProcessInfo.processInfo.systemUptime - began]) { a, _ in a }
    let text = try! JSONSerialization.data(withJSONObject: line, options: .sortedKeys)
    fputs(String(decoding: text, as: UTF8.self) + "\n", notes)
    fflush(notes)
}
/// Where to touch each thing, for a test that does not look for it.
var places: [String: [Double]] = [:]
func place(_ name: String, _ r: CGRect) { places[name] = [r.midX, r.midY] }

/// Says when each touch reached the app, by the touch and by the clock.
class Window: UIWindow {
    override func sendEvent(_ event: UIEvent) {
        for t in event.allTouches ?? [] where t.phase == .began || t.phase == .ended || t.phase == .cancelled {
            note("touch", ["phase": t.phase.rawValue, "stamp": t.timestamp - began, "event": event.timestamp - began,
                           "gestures": (t.gestureRecognizers ?? []).map { "\(type(of: $0)) \($0.state.rawValue)" }])
        }
        super.sendEvent(event)
    }
}

@main
class AppDelegate: UIResponder, UIApplicationDelegate {}

@objc(SceneDelegate)
class SceneDelegate: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?
    func sceneDidBecomeActive(_ scene: UIScene) { note("active") }
    func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options: UIScene.ConnectionOptions) {
        window = Window(windowScene: scene as! UIWindowScene)
        window!.rootViewController = env["SCREEN"] == "swiftui" ? UIHostingController(rootView: Things()) : Controls()
        window!.makeKeyAndVisible()
    }
}

class Controls: UIViewController, UITableViewDataSource, UITableViewDelegate, UIScrollViewDelegate {
    let table = UITableView(), scroll = UIScrollView(), field = UITextField()
    var named: [(String, UIView)] = []
    var shown = false

    func button(_ name: String) -> UIButton {
        let b = UIButton(type: .system, primaryAction: UIAction(title: name) { _ in note(name) })
        named.append((name, b))
        return b
    }
    func pad(_ name: String, _ gesture: UIGestureRecognizer) -> UILabel {
        let label = UILabel()
        label.text = name
        label.isUserInteractionEnabled = true
        label.addGestureRecognizer(gesture)
        named.append((name, label))
        return label
    }
    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        let toggle = UISwitch()
        toggle.addAction(UIAction { _ in note("switch") }, for: .valueChanged)
        toggle.accessibilityLabel = "switch"
        named.append(("switch", toggle))
        let twice = UITapGestureRecognizer(target: self, action: #selector(twice))
        twice.numberOfTapsRequired = 2
        field.placeholder = "text field"
        field.borderStyle = .roundedRect
        field.autocorrectionType = .no
        field.addAction(UIAction { _ in note("text field") }, for: .editingDidBegin)
        field.addAction(UIAction { [field] _ in note("typed", ["text": field.text ?? ""]) }, for: .editingChanged)
        named.append(("text field", field))
        scroll.delegate = self
        scroll.contentSize = CGSize(width: 200, height: 1000)
        let inside = button("button in a scroll view")
        inside.frame = CGRect(x: 0, y: 5, width: 220, height: 30)
        scroll.addSubview(inside)
        let below = UILabel(frame: CGRect(x: 0, y: 60, width: 200, height: 30))
        below.text = "drag from here"
        scroll.addSubview(below)
        named.append(("drag", below))
        table.dataSource = self
        table.delegate = self
        let once = UITapGestureRecognizer(target: self, action: #selector(once))
        let stack = UIStackView(arrangedSubviews: [button("button"), toggle, pad("tap", once), pad("double tap", twice),
                                                   pad("long press", UILongPressGestureRecognizer(target: self, action: #selector(long(_:)))), field, scroll, table])
        stack.axis = .vertical
        stack.spacing = 8
        stack.alignment = .leading
        stack.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(stack)
        for v in [scroll, table] { v.widthAnchor.constraint(equalToConstant: 260).isActive = true }
        scroll.heightAnchor.constraint(equalToConstant: 110).isActive = true
        table.heightAnchor.constraint(equalToConstant: 90).isActive = true
        NSLayoutConstraint.activate([stack.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor, constant: 10),
                                     stack.leadingAnchor.constraint(equalTo: view.leadingAnchor, constant: 20)])
    }
    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        if shown { return }
        shown = true
        for (name, v) in named { place(name, v.convert(v.bounds, to: nil)) }
        table.layoutIfNeeded()
        if let row = table.cellForRow(at: [0, 0]) { place("table row", row.convert(row.bounds, to: nil)) }
        // Something that never ends: an app that is never quite at rest.
        let busy = UIActivityIndicatorView(style: .medium)
        busy.center = CGPoint(x: view.bounds.midX, y: view.bounds.maxY - 60)
        view.addSubview(busy)
        busy.startAnimating()
        note("ready", ["places": places])
    }
    @objc func once() { note("tap") }
    @objc func twice() { note("double tap") }
    @objc func long(_ g: UILongPressGestureRecognizer) { if g.state == .began { note("long press") } }
    func scrollViewDidScroll(_ s: UIScrollView) { if s === scroll, s.contentOffset.y > 20 { note("drag", ["y": s.contentOffset.y]) } }
    func tableView(_ t: UITableView, numberOfRowsInSection s: Int) -> Int { 2 }
    func tableView(_ t: UITableView, cellForRowAt at: IndexPath) -> UITableViewCell {
        let cell = UITableViewCell()
        cell.textLabel?.text = at.row == 0 ? "table row" : "another row"
        return cell
    }
    func tableView(_ t: UITableView, didSelectRowAt at: IndexPath) { note("table row") }
}

struct Things: View {
    @State private var on = false
    @State private var text = ""
    @FocusState private var focus: Bool

    func here(_ name: String) -> some View {
        GeometryReader { g in Color.clear.onAppear { place(name, g.frame(in: .global)) } }
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Button("button") { note("button") }.background(here("button"))
            Toggle("switch", isOn: $on).labelsHidden().onChange(of: on) { note("switch") }.background(here("switch"))
            Text("tap").onTapGesture { note("tap") }.background(here("tap"))
            Text("double tap").onTapGesture(count: 2) { note("double tap") }.background(here("double tap"))
            Text("long press").onLongPressGesture { note("long press") }.background(here("long press"))
            TextField("text field", text: $text).autocorrectionDisabled().focused($focus).frame(width: 200).background(here("text field"))
                .onChange(of: focus) { if focus { note("text field") } }
                .onChange(of: text) { note("typed", ["text": text]) }
            ScrollView {
                VStack(alignment: .leading) {
                    Button("button in a scroll view") { note("button in a scroll view") }.background(here("button in a scroll view"))
                    Text("drag from here").padding(.top, 20).background(here("drag"))
                    Color.clear.frame(height: 900)
                }.background(GeometryReader { g in
                    Color.clear.onChange(of: g.frame(in: .named("scroll")).minY) { _, y in if y < -20 { note("drag", ["y": -y]) } }
                })
            }.coordinateSpace(.named("scroll")).frame(width: 260, height: 110)
            ProgressView()
            Spacer()
        }
        .padding(20)
        .frame(maxWidth: .infinity, alignment: .leading)
        .onAppear { DispatchQueue.main.async { note("ready", ["places": places]) } }
    }
}
