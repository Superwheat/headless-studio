// Only --sign-in starts this process. Leave Studio's URL associations alone.
#import <AppKit/AppKit.h>
#import <AuthenticationServices/AuthenticationServices.h>

@interface SignIn : NSPanel <ASWebAuthenticationPresentationContextProviding>
@end
@implementation SignIn
- (NSWindow *)presentationAnchorForWebAuthenticationSession:(ASWebAuthenticationSession *)session {
    return self;
}
- (void)close { exit(1); }
@end

int main(void) {
    @autoreleasepool {
        // A saved login may open the place without ever requesting a browser.
        char *line = NULL;
        size_t size = 0;
        if (getline(&line, &size, stdin) < 0) return 0;
        line[strcspn(line, "\r\n")] = 0;
        NSURL *page = [NSURL URLWithString:[NSString stringWithUTF8String:line]];
        free(line);
        if (![page.scheme isEqualToString:@"https"] || ![page.host hasSuffix:@".roblox.com"]) return 1;

        [NSApplication sharedApplication];
        [NSApp finishLaunching];
        SignIn *window = [[SignIn alloc] initWithContentRect:NSMakeRect(0, 0, 310, 64)
            styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable backing:NSBackingStoreBuffered defer:NO];
        window.title = @"Sign in to Roblox Studio";
        NSTextField *label = [NSTextField labelWithString:@"Complete sign-in in your browser."];
        label.frame = NSMakeRect(20, 20, 270, 22);
        [window.contentView addSubview:label];
        [window center];
        [window makeKeyAndOrderFront:nil];

        NSString *scheme = @"roblox-studio-auth";
        ASWebAuthenticationSession *session = [[ASWebAuthenticationSession alloc]
            initWithURL:page callbackURLScheme:scheme completionHandler:^(NSURL *answer, NSError *error) {
                if (error || ![answer.scheme isEqualToString:scheme]) exit(1);
                exit(puts(answer.absoluteString.UTF8String) < 0);
            }];
        session.presentationContextProvider = window;
        // For another account the browser must not use whoever is signed in there.
        session.prefersEphemeralWebBrowserSession = getenv("RENIUM_ADD_ACCOUNT") != NULL;
        if (![session start]) return 1;
        [NSApp run];
        return 1;
    }
}
