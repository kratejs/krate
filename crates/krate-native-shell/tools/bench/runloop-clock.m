// Independent, windowless diagnostics. Neither timer nor display callbacks count as content.
#import <AppKit/AppKit.h>
#import <QuartzCore/QuartzCore.h>
#import <math.h>
#import <dispatch/dispatch.h>

static double epochMs(void) {
    return 1000.0 * (CFAbsoluteTimeGetCurrent() + kCFAbsoluteTimeIntervalSince1970);
}

@interface Probe : NSObject
@property (nonatomic, strong) NSMutableArray *samples;
@property (nonatomic, strong) NSMutableArray *displayBrackets;
@end

@implementation Probe
- (void)tick:(CADisplayLink *)link {
    const double now = CACurrentMediaTime();
    const double wall = epochMs();
    const double after = CACurrentMediaTime();
    [_samples addObject:@[@(wall), @(now), @(link.timestamp), @(link.targetTimestamp)]];
    [_displayBrackets addObject:@(after)];
}
@end

int main(int argc, char **argv) {
    const BOOL useQueue = argc == 2 && strcmp(argv[1], "--main-queue") == 0;
    if (argc != 1 && !useQueue) return 1;
    @autoreleasepool {
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyAccessory];
        NSScreen *screen = NSScreen.mainScreen;
        if (!screen) return 2;
        Probe *probe = [Probe new];
        probe.samples = [NSMutableArray new];
        probe.displayBrackets = [NSMutableArray new];
        CADisplayLink *link = [screen displayLinkWithTarget:probe selector:@selector(tick:)];
        [link addToRunLoop:NSRunLoop.mainRunLoop forMode:NSRunLoopCommonModes];

        // Use Krate's own one-shot rearming pattern in a separate main loop.
        // Missed deadlines are recorded and skipped. Never catch up in a loop.
        NSMutableArray *ticks = [NSMutableArray new];
        NSMutableArray *timerBrackets = [NSMutableArray new];
        const double start = CACurrentMediaTime();
        const double begin = epochMs();
        const double hz = 60;
        __block NSInteger slot = 1;
        double (^recordTick)(void) = ^double{
            const double now = CACurrentMediaTime();
            const double wall = epochMs();
            const double after = CACurrentMediaTime();
            [ticks addObject:@[@(wall), @(now), @(slot), @(start + slot / hz)]];
            [timerBrackets addObject:@(after)];
            slot = MAX(slot + 1, (NSInteger)floor((now - start) * hz) + 1);
            return MAX(0, start + slot / hz - CACurrentMediaTime());
        };
        CFRunLoopTimerRef clock = NULL;
        dispatch_source_t source = nil;
        if (useQueue) {
            source = dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER, 0, 0, dispatch_get_main_queue());
            if (!source) return 3;
            __weak dispatch_source_t weakSource = source;
            dispatch_source_set_event_handler(source, ^{
                dispatch_source_t current = weakSource;
                if (!current) return;
                const double wait = recordTick();
                dispatch_source_set_timer(current, dispatch_time(DISPATCH_TIME_NOW, (int64_t)ceil(wait * NSEC_PER_SEC)),
                                          DISPATCH_TIME_FOREVER, 0);
            });
            dispatch_source_set_timer(source, dispatch_time(DISPATCH_TIME_NOW, (int64_t)ceil(NSEC_PER_SEC / hz)),
                                      DISPATCH_TIME_FOREVER, 0);
            dispatch_activate(source);
        } else {
            clock = CFRunLoopTimerCreateWithHandler(
                NULL, CFAbsoluteTimeGetCurrent() + 1 / hz, 1e9, 0, 0,
                ^(CFRunLoopTimerRef timer) {
                    const double wait = recordTick();
                    CFRunLoopTimerSetNextFireDate(timer, CFAbsoluteTimeGetCurrent() + wait);
                });
            if (!clock) return 3;
            CFRunLoopAddTimer(CFRunLoopGetMain(), clock, kCFRunLoopCommonModes);
        }
        puts("ready");
        fflush(stdout);
        [NSRunLoop.mainRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:8.0]];
        if (clock) {
            CFRunLoopTimerInvalidate(clock);
            CFRelease(clock);
        }
        if (source) dispatch_source_cancel(source);
        [link invalidate];
        NSDictionary *record = @{
          @"maximum_fps": @(screen.maximumFramesPerSecond),
          @"minimum_interval_s": @(screen.minimumRefreshInterval),
          @"maximum_interval_s": @(screen.maximumRefreshInterval),
          @"start_s": @(start), @"start_epoch_ms": @(begin), @"end_epoch_ms": @(epochMs()),
          @"timer_hz": @(hz),
          @"mechanism": useQueue ? @"dispatch-main" : @"cf-run-loop",
          @"timer_after_epoch_read_s": timerBrackets,
          @"display_after_epoch_read_s": probe.displayBrackets,
          @"timer_epoch_ms_arrival_s_slot_deadline_s": ticks,
          @"display_epoch_ms_arrival_s_timestamp_s_target_s": probe.samples
        };
        NSData *json = [NSJSONSerialization dataWithJSONObject:record options:0 error:nil];
        if (!json) return 4;
        [[NSFileHandle fileHandleWithStandardOutput] writeData:json];
        return 0;
    }
}
