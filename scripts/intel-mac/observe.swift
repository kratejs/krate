// Record only geometric overlap and activity for the requested child process.
// Neither window names nor other process identifiers are logged.
import AppKit
import CoreGraphics

guard let id = Int32(CommandLine.arguments[1]), let child = NSRunningApplication(processIdentifier: id) else {
  fatalError("The test process is not available")
}
func probe() -> [String: Any] {
  let all = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? []
  let active = child.isActive
  var ahead: [CGRect] = []
  for w in all {
    guard let bounds = w[kCGWindowBounds as String] as? [String: Any],
          let rect = CGRect(dictionaryRepresentation: bounds as CFDictionary),
          let alpha = w[kCGWindowAlpha as String] as? Double,
          let level = w[kCGWindowLayer as String] as? Int,
          alpha > 0.01, level >= 0, level <= 3, !rect.isEmpty else { continue }
    if w[kCGWindowOwnerPID as String] as? Int32 == id && (level == 0 || level == 3) {
      let largest = ahead.map { r -> Double in
        let box = r.intersection(rect)
        return box.isNull ? 0 : (box.width * box.height) / (rect.width * rect.height)
      }.max() ?? 0
      return ["active":active, "onScreen":true, "maxOverlap":largest, "asleep":CGDisplayIsAsleep(CGMainDisplayID()) != 0]
    }
    ahead.append(rect)
  }
  return ["active":active, "onScreen":false, "asleep":CGDisplayIsAsleep(CGMainDisplayID()) != 0]
}
let json = try JSONSerialization.data(withJSONObject: probe(), options:[.sortedKeys])
print(String(data:json,encoding:.utf8)!)
