#import <AppKit/AppKit.h>

bool smb_board_window(NSView *view, int pin, int through) {
    NSWindow *window = view.window;
    if (!window) return false;
    if (pin >= 0) window.level = pin ? NSFloatingWindowLevel : NSNormalWindowLevel;
    if (through >= 0) window.ignoresMouseEvents = through;
    return true;
}

void smb_title_bar(NSView *view, int dark) {
    NSWindow *window = view.window;
    NSAppearance *appearance = dark < 0 ? nil :
        [NSAppearance appearanceNamed:dark ? NSAppearanceNameDarkAqua : NSAppearanceNameAqua];
    if (window.appearance != appearance) {
        dispatch_async(dispatch_get_main_queue(), ^{ window.appearance = appearance; });
    }
}

void smb_close_window(NSView *view) {
    NSWindow *window = view.window;
    // Re-enter GPUI only after the menu action returns. Borderless boards lack a close button.
    dispatch_async(dispatch_get_main_queue(), ^{
        if ([window.delegate windowShouldClose:window]) [window close];
    });
}
