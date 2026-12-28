// Record activation changes and periodic checks only for our benchmark process.
import AppKit

guard let pid = Int32(CommandLine.arguments[1]),
      let app = NSRunningApplication(processIdentifier: pid) else { exit(1) }
func record(_ kind: String) {
    let value = app.isActive ? "true" : "false"
    print("[\(Date().timeIntervalSince1970 * 1000),\"\(kind)\",\(value)]")
    fflush(stdout)
}
let watch = app.observe(\.isActive, options: [.new]) { _, _ in record("change") }
let timer = Timer.scheduledTimer(withTimeInterval: 0.1, repeats: true) { _ in record("sample") }
FileHandle.standardInput.readabilityHandler = { handle in
    _ = handle.availableData
    DispatchQueue.main.async {
        record("end")
        exit(0)
    }
}
record("start")
RunLoop.main.run()
