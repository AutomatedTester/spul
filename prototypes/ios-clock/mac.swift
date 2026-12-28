// The cases that need no screen, as a program for the Mac: a quick check of
// clock.m before a simulator is asked.
import Foundation

@main
struct Mac {
    static func main() {
        Cases.shared.start()
        note("armed")
        RunLoop.main.run()
    }
}
