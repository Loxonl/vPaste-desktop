// Run with swift tests/macos-text-scripts.swift PID after opening Run script on the M1 fixture.
import AppKit

guard CommandLine.arguments.count == 2, let pid = pid_t(CommandLine.arguments[1]),
  pid > 0, AXIsProcessTrusted() else { fatalError("Expected the isolated app PID and Accessibility access") }
let ps = Process()
let pipe = Pipe()
ps.executableURL = URL(fileURLWithPath: "/bin/ps")
ps.arguments = ["-p", String(pid), "-o", "command="]
ps.standardOutput = pipe
try ps.run()
let command = String(decoding: pipe.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
ps.waitUntilExit()
guard command.contains("/vPaste --dev-mode --main-ui=native --memory-profile-dir /private/tmp/vpaste-memory-m1."),
  command.contains(" --native-panel-check") else { fatalError("Refusing a non-fixture process") }

func value(_ element: AXUIElement, _ key: String) -> AnyObject? {
  var result: CFTypeRef?
  AXUIElementCopyAttributeValue(element, key as CFString, &result)
  return result
}
func find(_ parent: AXUIElement, role: String, title: String? = nil) -> AXUIElement? {
  if value(parent, "AXRole") as? String == role,
    title == nil || value(parent, "AXTitle") as? String == title { return parent }
  for child in value(parent, "AXChildren") as? [AXUIElement] ?? [] {
    if let match = find(child, role: role, title: title) { return match }
  }
  return nil
}
func key(_ code: CGKeyCode) {
  for down in [true, false] {
    CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: down)?.postToPid(pid)
  }
  usleep(60000)
}

let app = AXUIElementCreateApplication(pid)
guard let window = (value(app, "AXWindows") as? [AXUIElement])?.first,
  let sheet = find(window, role: "AXSheet"), let preview = find(sheet, role: "AXTextArea"),
  let copy = find(sheet, role: "AXButton", title: "复制结果") else { fatalError("Open the Chinese script sheet") }
let board = NSPasteboard(name: .init("vpaste.m1.\(pid)"))
let before = board.changeCount
precondition(value(copy, "AXEnabled") as? Bool == false)
key(125) // Down
key(126) // Up
key(36) // Return
let expected = "苹果\n香蕉\n橙子"
for _ in 0..<80 {
  if value(preview, "AXValue") as? String == expected { break }
  usleep(50000)
}
precondition(value(preview, "AXValue") as? String == expected)
precondition(board.changeCount == before)
precondition(AXUIElementPerformAction(copy, kAXPressAction as CFString) == .success)
for _ in 0..<80 where board.string(forType: .string) != expected { usleep(50000) }
precondition(board.changeCount != before && board.string(forType: .string) == expected)
print("M1 preview and explicit isolated copy passed")
