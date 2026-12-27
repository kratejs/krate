// Independent, windowless diagnostics. Neither timer nor display callbacks count as content.
#import <AppKit/AppKit.h>
#import <QuartzCore/QuartzCore.h>
#import <math.h>

static double epochMs(void) {
    return 1000.0 * (CFAbsoluteTimeGetCurrent() + kCFAbsoluteTimeIntervalSince1970);
}

@interface Probe : NSObject
@property (nonatomic, strong) NSMutableArray *samples;
@end

@implementation Probe
- (void)tick:(CADisplayLink *)link {
    [_samples addObject:@[@(epochMs()), @(CACurrentMediaTime()), @(link.timestamp), @(link.targetTimestamp)]];
}
@end

int main(void) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyAccessory];
        NSScreen *screen = NSScreen.mainScreen;
        if (!screen) return 2;
        Probe *probe = [Probe new];
        probe.samples = [NSMutableArray new];
        CADisplayLink *link = [screen displayLinkWithTarget:probe selector:@selector(tick:)];
        [link addToRunLoop:NSRunLoop.mainRunLoop forMode:NSRunLoopCommonModes];

        // Use Krate's own one-shot rearming pattern in a separate main loop.
        // Missed deadlines are recorded and skipped. Never catch up in a loop.
        NSMutableArray *ticks = [NSMutableArray new];
        const double start = CACurrentMediaTime();
        const double begin = epochMs();
        const double hz = 60;
        __block NSInteger slot = 1;
        CFRunLoopTimerRef clock = CFRunLoopTimerCreateWithHandler(
            NULL, CFAbsoluteTimeGetCurrent() + 1 / hz, 1e9, 0, 0,
            ^(CFRunLoopTimerRef timer) {
                const double now = CACurrentMediaTime();
                const double wall = epochMs();
                [ticks addObject:@[@(wall), @(now), @(slot), @(start + slot / hz)]];
                slot = MAX(slot + 1, (NSInteger)floor((now - start) * hz) + 1);
                CFRunLoopTimerSetNextFireDate(timer, CFAbsoluteTimeGetCurrent() + MAX(0, start + slot / hz - now));
            });
        if (!clock) return 3;
        CFRunLoopAddTimer(CFRunLoopGetMain(), clock, kCFRunLoopCommonModes);
        puts("ready");
        fflush(stdout);
        [NSRunLoop.mainRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:8.0]];
        CFRunLoopTimerInvalidate(clock);
        CFRelease(clock);
        [link invalidate];
        NSDictionary *record = @{
          @"maximum_fps": @(screen.maximumFramesPerSecond),
          @"minimum_interval_s": @(screen.minimumRefreshInterval),
          @"maximum_interval_s": @(screen.maximumRefreshInterval),
          @"start_s": @(start), @"start_epoch_ms": @(begin), @"end_epoch_ms": @(epochMs()),
          @"timer_hz": @(hz),
          @"timer_epoch_ms_arrival_s_slot_deadline_s": ticks,
          @"display_epoch_ms_arrival_s_timestamp_s_target_s": probe.samples
        };
        NSData *json = [NSJSONSerialization dataWithJSONObject:record options:0 error:nil];
        if (!json) return 4;
        [[NSFileHandle fileHandleWithStandardOutput] writeData:json];
        return 0;
    }
}
