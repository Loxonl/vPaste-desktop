import AppKit
import XCTest

extension XCTestCase {
  /// Runs the main run loop for at least `minimum`, then until `condition` holds or
  /// `timeout` passes. AppKit/SwiftUI layout hops and debounce timers can finish later
  /// on a slow hosted runner than on a development Mac; callers still assert the result.
  @discardableResult
  func runMainLoop(
    atLeast minimum: TimeInterval = 0, timeout: TimeInterval = 2, until condition: () -> Bool
  ) -> Bool {
    RunLoop.main.run(until: Date(timeIntervalSinceNow: minimum))
    let deadline = Date(timeIntervalSinceNow: timeout)
    while !condition() && Date() < deadline {
      RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.01))
    }
    return condition()
  }
}
