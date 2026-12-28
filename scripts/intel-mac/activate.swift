import AppKit
guard let pid = Int32(CommandLine.arguments[1]), let app = NSRunningApplication(processIdentifier:pid) else { exit(2) }
if !app.isActive { _ = app.activate(options:[]) }
Thread.sleep(forTimeInterval: 0.5)
print(app.isActive)
