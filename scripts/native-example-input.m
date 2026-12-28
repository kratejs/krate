// Only linked into the native-input example. Deliver synthetic input to this
// process's real KrateCanvas. Never move the user's pointer or touch the
// general pasteboard.
#import <AppKit/AppKit.h>

// The selectors used by the AppKit destination during an external file drag.
@interface FileDrag : NSObject
@property(nonatomic, strong) NSPasteboard *draggingPasteboard;
@property(nonatomic) NSPoint draggingLocation;
@end
@implementation FileDrag
- (NSDragOperation)draggingSourceOperationMask { return NSDragOperationCopy; }
@end

static NSString *drop(NSView *view, NSString *file) {
    FileDrag *drag = [FileDrag new];
    drag.draggingLocation = [view convertPoint:NSMakePoint(100, 60) toView:nil];
    drag.draggingPasteboard = [NSPasteboard pasteboardWithUniqueName];
    @try {
        NSURL *url = [NSURL fileURLWithPath:file];
        if (![drag.draggingPasteboard setString:url.absoluteString forType:NSPasteboardTypeFileURL]) {
            return @"pasteboard failed";
        }
        id<NSDraggingInfo> info = (id)drag;
        [view draggingEntered:info];
        if (!([view draggingUpdated:info] & NSDragOperationCopy)) {
            [view draggingExited:info];
            return @"target refused file";
        }
        return [view performDragOperation:info] ? @"ok" : @"drop rejected";
    } @finally {
        [drag.draggingPasteboard releaseGlobally];
    }
}

static NSEvent *mouse(NSView *view, NSEventType type, NSArray *xy) {
    NSPoint point = NSMakePoint([xy[0] doubleValue], [xy[1] doubleValue]);
    return [NSEvent mouseEventWithType:type location:[view convertPoint:point toView:nil]
            modifierFlags:0 timestamp:NSProcessInfo.processInfo.systemUptime
            windowNumber:view.window.windowNumber context:nil eventNumber:0 clickCount:1 pressure:1];
}

static NSString *sendInput(NSDictionary *command) {
    for (NSWindow *window in NSApp.windows) {
        NSView *view = window.contentView;
        if (![view isKindOfClass:NSClassFromString(@"KrateCanvas")]) continue;
        if (command[@"keyCode"] && command[@"characters"]) {
            NSString *characters = command[@"characters"];
            BOOL down = [command[@"down"] boolValue];
            NSEvent *event = [NSEvent keyEventWithType:down ? NSEventTypeKeyDown : NSEventTypeKeyUp
                location:NSZeroPoint modifierFlags:0 timestamp:NSProcessInfo.processInfo.systemUptime
                windowNumber:window.windowNumber context:nil characters:characters
                charactersIgnoringModifiers:characters isARepeat:NO keyCode:[command[@"keyCode"] unsignedShortValue]];
            if (!event) return @"could not create key event";
            if (down) [view keyDown:event];
            else [view keyUp:event];
            return @"ok";
        }
        if (command[@"file"]) return drop(view, command[@"file"]);
        if (command[@"from"] && command[@"to"]) {
            [view mouseDown:mouse(view, NSEventTypeLeftMouseDown, command[@"from"])];
            [view mouseDragged:mouse(view, NSEventTypeLeftMouseDragged, command[@"to"])];
            [view mouseUp:mouse(view, NSEventTypeLeftMouseUp, command[@"to"])];
            return @"ok";
        }
        return @"unknown command";
    }
    return @"missing KrateCanvas";
}

// Consume atomically published commands on the main thread, between events.
__attribute__((constructor)) static void start(void) {
    dispatch_async(dispatch_get_main_queue(), ^{
        NSString *path = NSProcessInfo.processInfo.environment[@"KRATE_APPKIT_INPUT"];
        if (!path || ![NSProcessInfo.processInfo.environment[@"KRATE_TEST"] isEqual:@"1"]) return;
        [NSTimer scheduledTimerWithTimeInterval:0.03 repeats:YES block:^(NSTimer *timer) {
            NSData *data = [NSData dataWithContentsOfFile:path];
            if (!data) return;
            [[NSFileManager defaultManager] removeItemAtPath:path error:NULL];
            NSString *result = sendInput([NSJSONSerialization JSONObjectWithData:data options:0 error:NULL]);
            [result writeToFile:[path stringByAppendingString:@".reply"] atomically:YES
                       encoding:NSUTF8StringEncoding error:NULL];
        }];
    });
}
