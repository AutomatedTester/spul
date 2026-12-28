// The stand-in for the host agent: what Apple's own test agent sees of each
// screen, from outside the app.
import XCTest

final class Host: XCTestCase {
    @MainActor func testTrees() throws {
        continueAfterFailure = true
        let env = ProcessInfo.processInfo.environment
        let out = URL(fileURLWithPath: env["OUT"]!)
        for bundle in env["BUNDLES"]!.split(separator: ",").map(String.init) {
            for screen in env["SCREENS"]!.split(separator: ",").map(String.init) {
                let app = XCUIApplication(bundleIdentifier: bundle)
                app.launchEnvironment["SCREEN"] = screen
                app.launch()
                guard app.staticTexts["Checkout"].firstMatch.waitForExistence(timeout: 30) else {
                    XCTFail("\(bundle) never showed \(screen)")
                    continue
                }
                let from = Date()
                let tree = plain(try app.snapshot())
                let ms = Date().timeIntervalSince(from) * 1000
                let data = try JSONSerialization.data(withJSONObject: ["tree": tree, "ms": ms])
                try data.write(to: out.appendingPathComponent("\(bundle) \(screen).json"))
                app.terminate()
            }
        }
    }

    @MainActor private func plain(_ s: XCUIElementSnapshot) -> [String: Any] {
        ["elementType": Int(s.elementType.rawValue), "label": s.label, "identifier": s.identifier,
         "value": s.value.map { "\($0)" } ?? "", "placeholderValue": s.placeholderValue ?? "",
         "enabled": s.isEnabled, "selected": s.isSelected,
         "frame": [s.frame.minX, s.frame.minY, s.frame.width, s.frame.height].map { $0.isFinite ? Double($0) : 0 },
         "children": s.children.map(plain)]
    }
}
