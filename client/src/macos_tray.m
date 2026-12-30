#import <AppKit/AppKit.h>
#import <dispatch/dispatch.h>
#include <stdbool.h>

// Do not replace winit's application or window delegate. Background calls
// for the tray and the privacy panels dispatch all UI work to the main queue.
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

// A visible local stop button is kept above each click-through backdrop.
// Only the local approval dialog can request this. Never change input policy.
@interface YLPrivacy : NSObject
@property(nonatomic,strong) NSMutableArray<NSPanel *> *panels;
@property(atomic) BOOL stopped;
- (void)stop:(id)sender;
@end
@implementation YLPrivacy
- (void)stop:(id)sender { self.stopped = YES; }
@end

static YLPrivacy *privacy;
static NSPanel *privacyPanel(NSRect rect) {
    NSPanel *panel = [[NSPanel alloc] initWithContentRect:rect
        styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
        backing:NSBackingStoreBuffered defer:NO];
    panel.title = @"远联 · 本机隐私屏";
    panel.releasedWhenClosed = NO;
    panel.hidesOnDeactivate = NO;
    panel.hasShadow = NO;
    panel.level = NSStatusWindowLevel + 1;
    panel.backgroundColor = NSColor.blackColor;
    panel.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces |
        NSWindowCollectionBehaviorFullScreenAuxiliary | NSWindowCollectionBehaviorStationary;
    return panel;
}

bool yl_curtain_open(void) {
    __block BOOL ok = NO;
    dispatch_sync(dispatch_get_main_queue(), ^{
        if (privacy || !NSScreen.screens.count) return;
        YLPrivacy *session = [YLPrivacy new];
        session.panels = [NSMutableArray array];
        for (NSScreen *screen in NSScreen.screens) {
            NSRect frame = screen.frame;
            NSPanel *cover = privacyPanel(frame);
            cover.ignoresMouseEvents = YES;
            NSTextField *label = [NSTextField labelWithString:@"远联  ·  远程协助中"];
            label.textColor = NSColor.whiteColor;
            label.font = [NSFont systemFontOfSize:20 weight:NSFontWeightMedium];
            [label sizeToFit];
            [label setFrameOrigin:NSMakePoint((frame.size.width-label.frame.size.width)/2, frame.size.height/2)];
            [cover.contentView addSubview:label];
            [session.panels addObject:cover];
            [cover orderFrontRegardless];

            NSPanel *bar = privacyPanel(NSMakeRect(NSMinX(frame)+20, NSMinY(frame)+48, 182, 40));
            bar.level = cover.level + 1;
            NSButton *end = [NSButton buttonWithTitle:@"结束协助并恢复显示" target:session action:@selector(stop:)];
            end.frame = bar.contentView.bounds;
            [bar.contentView addSubview:end];
            [session.panels addObject:bar];
            [bar orderFrontRegardless];
        }
        for (NSPanel *panel in session.panels) {
            if (!panel.visible) {
                for (NSPanel *p in session.panels) [p orderOut:nil];
                return;
            }
        }
        [NSNotificationCenter.defaultCenter addObserver:session selector:@selector(stop:)
            name:NSApplicationDidChangeScreenParametersNotification object:nil];
        privacy = session;
        ok = YES;
    });
    return ok;
}

bool yl_curtain_stopped(void) {
    // Only this worker publishes and clears privacy. The button changes an atomic property.
    return privacy.stopped;
}

void yl_curtain_close(void) {
    dispatch_sync(dispatch_get_main_queue(), ^{
        if (!privacy) return;
        [NSNotificationCenter.defaultCenter removeObserver:privacy];
        for (NSPanel *panel in privacy.panels) [panel orderOut:nil];
        privacy = nil;
    });
}
