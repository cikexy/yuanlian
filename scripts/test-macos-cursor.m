// Check the real ScreenCaptureKit settings without recording the CI desktop.
#import "../client/src/macos_video.m"
#include <assert.h>

int main(void) {
    @autoreleasepool {
        if (@available(macOS 12.3, *)) {
            SCStreamConfiguration *control = screenConfiguration(1920, 1080, 60, 0);
            SCStreamConfiguration *watch = screenConfiguration(1920, 1080, 60, 1);
            assert(control && !control.showsCursor);
            assert(watch && watch.showsCursor);
        }
    }
    return 0;
}
