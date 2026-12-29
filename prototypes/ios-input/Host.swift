// The stand-in for the host agent: touches the app from outside, while the
// clock inside it stands still, and says when each touch landed.
import XCTest

final class Host: XCTestCase {
    static let cases = ["button", "switch", "tap", "double tap", "long press", "table row", "button in a scroll view", "drag", "text field"]
    let env = ProcessInfo.processInfo.environment
    var notes = URL(fileURLWithPath: "/dev/null")
    var clock = false
    var runs = false
    var marked = false
    var outFolder = URL(fileURLWithPath: "/dev/null")
    var moved = 0.0

    func seen(_ name: String) -> [String: Any]? {
        let text = (try? String(contentsOf: notes, encoding: .utf8)) ?? ""
        return text.split(separator: "\n").lazy
            .compactMap { (try? JSONSerialization.jsonObject(with: Data($0.utf8))) as? [String: Any] }
            .first { $0["case"] as? String == name }
    }
    /// Lets XCTest work while it waits.
    @MainActor func until(_ seconds: Double, _ done: () -> Bool) -> Bool {
        let end = Date().addingTimeInterval(seconds)
        while !done() {
            if Date() > end { return false }
            RunLoop.current.run(until: Date().addingTimeInterval(0.005))
        }
        return true
    }
    func step(_ seconds: Double) {
        moved += seconds
        _ = spul_ask("to \(Int(moved * 1e9))")
    }
    /// How a touch landed: at once, or only once the app's clock had moved.
    @MainActor func landed(_ name: String, from: Date) -> [String: Any] {
        if runs {  // the clock keeps pace with the real one until it lands
            let done = until(["text field", "typed", "long press"].contains(name) ? 8 : 4) { self.seen(name) != nil }
            if !done && !marked {
                // The script on the Mac looks at what the app is doing.
                marked = true
                try? Data().write(to: outFolder.appendingPathComponent("stuck-\(name)-\(notes.lastPathComponent.replacingOccurrences(of: ".notes", with: ""))"))
                let looked = outFolder.appendingPathComponent("looked-\(name)-\(notes.lastPathComponent.replacingOccurrences(of: ".notes", with: ""))").path
                _ = until(90) { FileManager.default.fileExists(atPath: looked) }
            }
            return done ? ["landed": "at once", "ms": Date().timeIntervalSince(from) * 1000] : ["landed": "never"]
        }
        // The first keyboard takes seconds to come up.
        if until(["text field", "typed"].contains(name) ? 8 : 3, { self.seen(name) != nil }) {
            return ["landed": "at once", "ms": Date().timeIntervalSince(from) * 1000]
        }
        if clock {
            for tenth in 1...15 {
                step(0.1)
                if until(0.05, { self.seen(name) != nil }) { return ["landed": "after \(Double(tenth) / 10) s of its clock"] }
            }
        }
        return ["landed": "never"]
    }

    @MainActor func testInput() throws {
        continueAfterFailure = true
        signal(SIGPIPE, SIG_IGN)  // an app that is gone is an answer
        let out = URL(fileURLWithPath: env["OUT"]!)
        var all: [String: Any] = ["waits": spul_waits(true)]
        for screen in ["uikit", "swiftui"] {
            for (clock, way) in [(false, "direct"), (true, "clock runs"), (true, "clock runs, again"), (true, "clock runs, a third time"),
                                 (true, "clock runs, a fourth time"), (true, "clock runs, a fifth time")] {
                let key = "\(screen), \(clock ? "clock stopped" : "real time"), \(way)"
                all[key] = run(screen, clock, way, out)
                try JSONSerialization.data(withJSONObject: all, options: [.prettyPrinted, .sortedKeys]).write(to: out.appendingPathComponent("host.json"))
            }
        }
    }

    @MainActor func run(_ screen: String, _ clock: Bool, _ way: String, _ out: URL) -> [String: Any] {
        self.clock = clock
        runs = way.hasPrefix("clock runs")
        moved = 0
        marked = false
        outFolder = out
        notes = out.appendingPathComponent("\(screen)-\(clock)-\(way).notes")
        try? Data().write(to: notes)
        _ = spul_waits(way == "tap")
        let app = XCUIApplication(bundleIdentifier: env["BUNDLE"]!)
        app.launchEnvironment = ["SCREEN": screen, "NOTES": notes.path]
        if clock {
            app.launchEnvironment["DYLD_INSERT_LIBRARIES"] = env["CLOCK"]!
            if way.contains("only ") { app.launchEnvironment["SPUL_TRY"] = way.components(separatedBy: "only ")[1] }
            app.launchEnvironment["SPUL_SITES"] = out.appendingPathComponent("\(screen)-\(way).sites").path
            app.launchEnvironment["SPUL_SLOW"] = out.appendingPathComponent("\(screen)-\(way).slow").path
            app.launchEnvironment["SPUL_PORT"] = "\(spul_listen())"
        }
        var row: [String: Any] = [:]
        var from = Date()
        app.launch()
        defer { app.terminate() }
        row["launch_ms"] = Date().timeIntervalSince(from) * 1000
        if clock && !spul_accept(20) { return row.merging(["error": "the clock never connected"]) { a, _ in a } }
        var ready = until(10) { self.seen("ready") != nil }
        while !ready && clock && moved < 2 { step(0.1); ready = until(0.05) { self.seen("ready") != nil } }
        guard ready, let places = seen("ready")?["places"] as? [String: [Double]] else { return row.merging(["error": "never ready"]) { a, _ in a } }
        row["ready_after_s_of_its_clock"] = moved
        // On a slow Mac an app can say it is ready and never be shown.
        if !until(20, { self.seen("active") != nil && app.state == .runningForeground }) {
            return row.merging(["error": "the app was never shown (state \(app.state.rawValue), active \(seen("active") != nil))"]) { a, _ in a }
        }

        // Waiting can take minutes, so that way tries one button only.
        let brief = way == "tap"
        for name in brief ? ["button"] : Self.cases {
            guard let at = places[name] else { continue }
            var said: [String: Any] = [:]
            from = Date()
            if !way.hasPrefix("tap") {
                var refused: String?, taken = false
                if runs { _ = spul_ask("run") }
                spul_touch(steps(name, at[0], at[1])) { e in DispatchQueue.main.async { refused = e; taken = true } }
                said = landed(name, from: from)
                if !until(10, { taken }) { said["error"] = "the system never said it took the touch" }
                if runs { _ = spul_ask("stop") }
                if let refused { said["error"] = refused }
            } else {
                if ["double tap", "long press", "drag"].contains(name) { continue }
                let thing = app.descendants(matching: .any)[name].firstMatch
                thing.tap()
                said["tap_returned_ms"] = Date().timeIntervalSince(from) * 1000
                said.merge(landed(name, from: from)) { a, _ in a }
            }
            row[name] = said
        }
        if seen("text field") != nil {
            from = Date()
            var refused: String?, taken = false
            if runs { _ = spul_ask("run on") }  // text is no touch
            spul_type("mug") { e in DispatchQueue.main.async { refused = e; taken = true } }
            var said = landed("typed", from: from)
            if !until(10, { taken }) { said["error"] = "the system never said it took the text" }
            if runs { _ = spul_ask("stop") }
            if let refused { said["error"] = refused }
            row["typed"] = said
        }
        if clock { row["clock"] = spul_ask("sites") ?? "no answer" }
        return row
    }

    func steps(_ name: String, _ x: Double, _ y: Double) -> [[NSNumber]] {
        func s(_ kind: Int, _ y: Double, _ at: Double) -> [NSNumber] { [kind as NSNumber, x as NSNumber, y as NSNumber, at as NSNumber] }
        switch name {
        case "double tap": return [s(0, y, 0), s(2, y, 0.05), s(0, y, 0.15), s(2, y, 0.2)]
        case "long press": return [s(0, y, 0), s(2, y, 3)]
        case "drag": return [s(0, y, 0)] + (1...6).map { s(1, y - Double($0) * 10, Double($0) * 0.03) } + [s(2, y - 60, 0.25)]
        default: return [s(0, y, 0), s(2, y, 0.05)]
        }
    }
}
