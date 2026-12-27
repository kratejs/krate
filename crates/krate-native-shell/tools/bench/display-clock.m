// A windowless AppKit reference clock for the hosted Mac. No user input or screen capture.
#import <AppKit/AppKit.h>
#import <QuartzCore/QuartzCore.h>

@interface ClockProbe : NSObject
@property (nonatomic, strong) NSMutableArray *samples;
@end

@implementation ClockProbe
- (void)tick:(CADisplayLink *)link {
    [_samples addObject:@[@(CACurrentMediaTime()), @(link.timestamp), @(link.targetTimestamp)]];
}
@end

int main(void) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        NSScreen *screen = NSScreen.mainScreen;
        if (!screen) return 2;
        ClockProbe *probe = [ClockProbe new];
        probe.samples = [NSMutableArray new];
        CADisplayLink *link = [screen displayLinkWithTarget:probe selector:@selector(tick:)];
        [link addToRunLoop:NSRunLoop.mainRunLoop forMode:NSRunLoopCommonModes];
        [NSRunLoop.mainRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:5.0]];
        [link invalidate];
        NSDictionary *record = @{
          @"maximum_fps": @(screen.maximumFramesPerSecond),
          @"minimum_interval_s": @(screen.minimumRefreshInterval),
          @"maximum_interval_s": @(screen.maximumRefreshInterval),
          @"samples_s": probe.samples
        };
        NSData *json = [NSJSONSerialization dataWithJSONObject:record options:0 error:nil];
        if (!json) return 3;
        [[NSFileHandle fileHandleWithStandardOutput] writeData:json];
        return 0;
    }
}
