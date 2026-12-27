// Run on a macOS desktop. Exercise AppKit's real status item and menu actions
// with a window delegate that queues a close request just like winit does.
#import "../client/src/macos_tray.m"
#include <assert.h>

@interface TestDelegate : NSObject <NSWindowDelegate>
@property(nonatomic) BOOL closeRequested;
@end
@implementation TestDelegate
- (BOOL)windowShouldClose:(NSWindow *)sender {
    self.closeRequested = YES;
    return NO;
}
@end

int main(void) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyRegular];
        [NSApp finishLaunching];
        NSWindow *window = [[NSWindow alloc] initWithContentRect:NSMakeRect(5,5,180,100)
            styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable
            backing:NSBackingStoreBuffered defer:NO];
        TestDelegate *delegate = [TestDelegate new];
        window.delegate = delegate;
        [window makeKeyAndOrderFront:nil];
        NSData *icon = [NSData dataWithContentsOfFile:@"client/assets/window.png"];
        assert(yl_tray_install((__bridge void *)window.contentView, icon.bytes, icon.length));
        assert(tray.item.button.image);
        NSMenu *menu = tray.item.menu;
        assert(menu.numberOfItems == 5);
        NSWindow *session = [[NSWindow alloc] initWithContentRect:NSMakeRect(200,5,180,100)
            styleMask:NSWindowStyleMaskTitled backing:NSBackingStoreBuffered defer:NO];
        [session orderFront:nil];
        assert(yl_tray_hide());
        assert(session.visible);
        [session orderOut:nil];
        assert(!window.visible);
        [menu performActionForItemAtIndex:0];
        assert(window.visible);
        [menu performActionForItemAtIndex:1];
        assert(yl_tray_take_settings() && !yl_tray_take_settings());
        [menu performActionForItemAtIndex:2];
        assert(!window.visible);
        [menu performActionForItemAtIndex:4];
        assert(delegate.closeRequested && !yl_tray_hide());
        yl_tray_remove();
        assert(!tray);
    }
    return 0;
}
