#import <AppKit/AppKit.h>
#import <dispatch/dispatch.h>
#include <stdbool.h>

// Do not replace winit's application or window delegate. The only operation
// callable off the main thread is yl_tray_show_async.
@interface YLTray : NSObject
@property(nonatomic, weak) NSWindow *window;
@property(nonatomic, strong) NSStatusItem *item;
@property(nonatomic, weak) NSMenuItem *quitShortcut;
@property(nonatomic, copy) NSString *oldQuitTitle;
@property(nonatomic) BOOL settings;
@property(nonatomic) BOOL quitting;
- (void)show:(id)sender;
- (void)hide:(id)sender;
- (void)openSettings:(id)sender;
- (void)quit:(id)sender;
@end

static YLTray *tray;

@implementation YLTray
- (void)show:(id)sender {
    [NSApp unhide:nil];
    if (self.window.miniaturized) [self.window deminiaturize:nil];
    [self.window makeKeyAndOrderFront:nil];
    [NSApp activateIgnoringOtherApps:YES];
}
- (void)openSettings:(id)sender {
    self.settings = YES;
    [self show:nil];
}
- (void)hide:(id)sender {
    // Hiding NSApp depends on activation and also hides remote desktops.
    // Order out just the root, even when the app is not active.
    [self.window orderOut:nil];
}
- (void)becameActive:(NSNotification *)notification {
    if (self.quitting || self.window.visible || self.window.miniaturized) return;
    for (NSWindow *other in NSApp.windows) {
        if (other.canBecomeMainWindow && other.visible) return;
    }
    [self.window makeKeyAndOrderFront:nil];
}
- (void)quit:(id)sender {
    self.quitting = YES;
    [self show:nil];
    // winit delivers CloseRequested. Allow eframe to shut down normally.
    [self.window performClose:nil];
}
@end

bool yl_tray_install(void *view, const unsigned char *icon, size_t len) {
    NSWindow *window = [(__bridge NSView *)view window];
    if (!window || tray) return false;

    NSStatusItem *item = [NSStatusBar.systemStatusBar statusItemWithLength:NSSquareStatusItemLength];
    if (!item.button) {
        if (item) [NSStatusBar.systemStatusBar removeStatusItem:item];
        return false;
    }
    tray = [YLTray new];
    tray.window = window;
    tray.item = item;
    [NSNotificationCenter.defaultCenter addObserver:tray
        selector:@selector(becameActive:) name:NSApplicationDidBecomeActiveNotification object:NSApp];
    NSImage *image = [[NSImage alloc] initWithData:[NSData dataWithBytes:icon length:len]];
    if (image) {
        image.size = NSMakeSize(18, 18);
        item.button.image = image;
    } else {
        item.button.title = @"远";
    }
    item.button.toolTip = @"远联";

    NSMenu *menu = [[NSMenu alloc] initWithTitle:@"远联"];
    [menu addItemWithTitle:@"打开远联" action:@selector(show:) keyEquivalent:@""].target = tray;
    [menu addItemWithTitle:@"设置…" action:@selector(openSettings:) keyEquivalent:@""].target = tray;
    [menu addItemWithTitle:@"收起到菜单栏" action:@selector(hide:) keyEquivalent:@""].target = tray;
    [menu addItem:NSMenuItem.separatorItem];
    [menu addItemWithTitle:@"退出远联" action:@selector(quit:) keyEquivalent:@""].target = tray;
    item.menu = menu;

    // winit's default Cmd-Q calls terminate: directly, bypassing eframe.
    for (NSMenuItem *entry in NSApp.mainMenu.itemArray.firstObject.submenu.itemArray) {
        if (entry.action == @selector(terminate:)) {
            tray.quitShortcut = entry;
            tray.oldQuitTitle = entry.title;
            entry.title = @"收起到菜单栏";
            entry.action = @selector(hide:);
            entry.target = tray;
            break;
        }
    }
    return true;
}

bool yl_tray_hide(void) {
    if (!tray.window || tray.quitting || !tray.item.button) return false;
    [tray hide:nil];
    return true;
}

void yl_tray_show_async(void) {
    dispatch_async(dispatch_get_main_queue(), ^{
        if (!tray.quitting) [tray show:nil];
    });
}

bool yl_tray_take_settings(void) {
    BOOL settings = tray.settings;
    tray.settings = NO;
    return settings;
}

void yl_tray_remove(void) {
    if (!tray) return;
    NSMenuItem *entry = tray.quitShortcut;
    entry.title = tray.oldQuitTitle;
    entry.target = nil;
    entry.action = @selector(terminate:);
    [NSNotificationCenter.defaultCenter removeObserver:tray];
    [NSStatusBar.systemStatusBar removeStatusItem:tray.item];
    tray = nil;
}
