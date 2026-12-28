// What an app does with time, with nothing of Spul in it. Each case sets
// something to happen DUE seconds from now, and writes down when it did, by
// three clocks of its own.
import Combine
import Foundation
import QuartzCore

let due = Double(ProcessInfo.processInfo.environment["CASE_DUE"] ?? "30")!
let began = (date: Date(), up: DispatchTime.now(), steady: ContinuousClock.now)
private let notes = ProcessInfo.processInfo.environment["CASE_FILE"].flatMap { fopen($0, "a") }

func note(_ name: String, _ more: [String: Any] = [:]) {
    var line = more
    line["case"] = name
    line["date"] = Date().timeIntervalSince(began.date)
    line["up"] = Double(DispatchTime.now().uptimeNanoseconds - began.up.uptimeNanoseconds) / 1e9
    let steady = (ContinuousClock.now - began.steady).components
    line["steady"] = Double(steady.seconds) + Double(steady.attoseconds) / 1e18
    let text = try! JSONSerialization.data(withJSONObject: line, options: .sortedKeys)
    fputs(String(decoding: text, as: UTF8.self) + "\n", notes)
    fflush(notes)
}

// Who called, on the error output, once for each name.
private var traced: Set<String> = []
func trace(_ name: String) {
    guard Thread.isMainThread, traced.insert(name).inserted else { return }
    fputs("TRACE \(name)\n" + Thread.callStackSymbols.prefix(30).joined(separator: "\n") + "\n", stderr)
}

final class Cases: NSObject {
    static let shared = Cases()
    var kept: [Any] = []
    let work = DispatchQueue(label: "work")

    func start() {
        _ = began
        kept.append(Timer.scheduledTimer(withTimeInterval: due, repeats: false) { _ in note("Timer.scheduledTimer") })
        let added = Timer(timeInterval: due, repeats: false) { _ in note("RunLoop.add(Timer)") }
        RunLoop.main.add(added, forMode: .common)
        kept.append(added)
        perform(#selector(performed), with: nil, afterDelay: due)
        kept.append(Timer.publish(every: due, on: .main, in: .common).autoconnect().first().sink { _ in note("Timer.publish") })
        let typed = PassthroughSubject<Int, Never>()
        kept.append(typed.debounce(for: .seconds(due), scheduler: DispatchQueue.main).sink { _ in note("Combine debounce, main queue") })
        kept.append(typed.debounce(for: .seconds(due), scheduler: RunLoop.main).sink { _ in note("Combine debounce, run loop") })
        typed.send(1)
        DispatchQueue.main.asyncAfter(deadline: .now() + due) { note("DispatchQueue.main.asyncAfter") }
        DispatchQueue.main.asyncAfter(wallDeadline: .now() + due) { note("asyncAfter(wallDeadline:)") }
        work.asyncAfter(deadline: .now() + due) { note("asyncAfter, a queue of its own") }
        let source = DispatchSource.makeTimerSource(queue: work)
        source.schedule(deadline: .now() + due)
        source.setEventHandler { note("DispatchSourceTimer") }
        source.resume()
        kept.append(source)
        Task { @MainActor in try await Task.sleep(for: .seconds(due)); note("Task.sleep(for:), main actor") }
        Task.detached { try await Task.sleep(for: .seconds(due)); note("Task.sleep(for:), detached") }
        Task.detached { try await Task.sleep(nanoseconds: UInt64(due * 1e9)); note("Task.sleep(nanoseconds:)") }
        Task.detached { try await Task.sleep(until: .now + .seconds(due), clock: .suspending); note("Task.sleep(until:), suspending") }
        var ticks = 0
        kept.append(Timer.scheduledTimer(withTimeInterval: due / 10, repeats: true) { t in
            ticks += 1
            if ticks == 10 { t.invalidate(); note("Timer, tenth repeat") }
        })
    }
    @objc func performed() { note("perform(afterDelay:)") }
}
