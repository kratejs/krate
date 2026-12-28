#import <AppKit/AppKit.h>
#import <CoreGraphics/CoreGraphics.h>

static NSDictionary *info(CGDisplayModeRef m) {
    return @{@"width": @(CGDisplayModeGetWidth(m)), @"height": @(CGDisplayModeGetHeight(m)),
             @"pixels_w": @(CGDisplayModeGetPixelWidth(m)), @"pixels_h": @(CGDisplayModeGetPixelHeight(m)),
             @"refresh_hz": @(CGDisplayModeGetRefreshRate(m)), @"desktop": @(CGDisplayModeIsUsableForDesktopGUI(m))};
}

int main(void) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        NSScreen *screen = NSScreen.mainScreen;
        if (!screen) return 2;
        CGDirectDisplayID display = [screen.deviceDescription[@"NSScreenNumber"] unsignedIntValue];
        CGDisplayModeRef current = CGDisplayCopyDisplayMode(display);
        if (!current) return 3;
        NSArray *list = CFBridgingRelease(CGDisplayCopyAllDisplayModes(display,
            (__bridge CFDictionaryRef)@{(__bridge NSString *)kCGDisplayShowDuplicateLowResolutionModes: @YES}));
        if (!list.count) return 4;
        NSMutableArray *reported = [NSMutableArray array];
        for (id item in list) [reported addObject:info((__bridge CGDisplayModeRef)item)];
        NSDictionary *output = @{@"active": info(current), @"available":reported,
           @"max_fps":@(screen.maximumFramesPerSecond), @"scale":@(screen.backingScaleFactor)};
        CGDisplayModeRelease(current);
        NSData *json=[NSJSONSerialization dataWithJSONObject:output options:0 error:nil];
        if (!json) return 5;
        [[NSFileHandle fileHandleWithStandardOutput] writeData:json];
    }
    return 0;
}
