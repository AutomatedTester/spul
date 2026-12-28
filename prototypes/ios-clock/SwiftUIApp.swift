import SwiftUI

@main
struct CasesApp: App {
    var body: some Scene { WindowGroup { Screen() } }
}

final class Seen { static var width = 0.0 }

struct Bar: Shape {
    var width: Double
    var animatableData: Double { get { width } set { width = newValue } }
    func path(in rect: CGRect) -> Path {
        Seen.width = width
        if width > 0.02 { trace("a frame of an animation") }
        return Path(CGRect(x: 0, y: 0, width: width * 200, height: 20))
    }
}

struct Screen: View {
    @State private var wide = 0.0
    @State private var faded = false
    @State private var there = true
    @State private var began: Date?
    @State private var shown = false

    var body: some View {
        VStack {
            Bar(width: wide).frame(width: 200, height: 20)
            Text("Fades").opacity(faded ? 0 : 1)
            if there { Text("Goes").transition(.slide).onDisappear { note("transition, onDisappear") } }
            if let began {
                TimelineView(.periodic(from: began, by: due)) { at in
                    Text("\(at.date.timeIntervalSince(began))").onChange(of: at.date) { _, _ in note("TimelineView") }
                }
            }
            ProgressView()
        }
        .task {
            try? await Task.sleep(for: .seconds(due))
            note(".task, Task.sleep")
        }
        .onAppear { shown = true }
        // Once it has been drawn. What changes before that has nothing to go from,
        // so SwiftUI may end its animation at once.
        .onChange(of: shown) {
            Cases.shared.start()
            began = Date()
            withAnimation(.linear(duration: due)) { wide = 1 } completion: { note("withAnimation, completion") }
            DispatchQueue.main.asyncAfter(deadline: .now() + due / 2) { note("withAnimation, half way", ["at": Seen.width]) }
            withAnimation(.easeInOut(duration: due)) { faded = true } completion: {
                note("opacity, completion")
                trace("opacity, completion")
            }
            withAnimation(.linear(duration: due)) { there = false }
            note("armed")
        }
    }
}
