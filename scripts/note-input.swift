// Only deliver keys to the child that the smoke test started.
import AppKit

let pid = pid_t(CommandLine.arguments[1])!
let info = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as! [[String: Any]]
guard let window = info.first(where: {
    $0[kCGWindowOwnerPID as String] as? pid_t == pid && $0[kCGWindowLayer as String] as? Int == 0
}), let id = window[kCGWindowNumber as String] as? Int else {
    fatalError("No visible window owned by the installed app")
}
print(id)
for arg in CommandLine.arguments.dropFirst(2) {
    if arg == "quit" {
        guard NSRunningApplication(processIdentifier: pid)?.terminate() == true else {
            fatalError("Could not send the application quit event")
        }
        break
    }
    guard CGPreflightPostEventAccess() else { fatalError("Need permission to send key events") }
    for down in [true, false] {
        let event = CGEvent(keyboardEventSource: nil, virtualKey: CGKeyCode(arg)!, keyDown: down)!
        event.flags = []
        event.postToPid(pid)
        usleep(50000)
    }
}
