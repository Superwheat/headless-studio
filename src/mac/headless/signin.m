// Studio keeps its sign-in as cookies. macOS writes those to their file two seconds late, and
// a running program never looks there again. Roblox takes a token for a renewal only once, so
// an engine that still finds the old one is refused, and one that ends too soon loses the new
// one. Studio renews in one engine at a time, and that one checks first whether the sign-in is
// new already. For that, read the file each time and have each change in it at once.
#import <Foundation/Foundation.h>
#include <fcntl.h>
#include <objc/runtime.h>
#include <sys/file.h>
#include <unistd.h>

@interface NSHTTPCookieStorage (File)
// Takes over what others have changed in the file, and writes what is changed here.
- (void)_saveCookies;
@end

// Studio's workers have no autorelease pool. Release what this creates. The answer is the caller's.
static id use(NSHTTPCookieStorage *cookies, bool change, id (^work)(void)) {
    static NSString *path;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        path = [[NSHomeDirectory() stringByAppendingPathComponent:@"Library/HTTPStorages/cookies.lock"] retain];
    });
    id answer;
    @autoreleasepool {
        int lock = open(path.fileSystemRepresentation, O_RDWR | O_CREAT | O_CLOEXEC, 0600);
        while (flock(lock, LOCK_EX) && errno == EINTR) {}
        [cookies _saveCookies];
        answer = [work() retain];
        if (change) [cookies _saveCookies];
        close(lock);
    }
    return answer;
}

// Studio only takes an answer over from the last jump of the function it called, so what needs
// that function's frame is in one of its own. Until then each look left the cookies it found.
extern id objc_autoreleaseReturnValue(id);
typedef id (*Find)(id, SEL, id);
__attribute__((noinline)) static id look(Find find, id self, NSURL *url) {
    return use(self, false, ^{ return find(self, @selector(cookiesForURL:), url); });
}

__attribute__((constructor)) static void shareSignIn(void) {
    Class class = NSHTTPCookieStorage.class;
    if (strcmp(getprogname(), "ReniumEngine") || ![class instancesRespondToSelector:@selector(_saveCookies)]) return;
    Method get = class_getInstanceMethod(class, @selector(cookiesForURL:));
    Find find = (Find)method_getImplementation(get);
    method_setImplementation(get, imp_implementationWithBlock(^id(id self, NSURL *url) {
        return objc_autoreleaseReturnValue(look(find, self, url));
    }));
    Method set = class_getInstanceMethod(class, @selector(setCookie:));
    void (*keep)(id, SEL, id) = (void (*)(id, SEL, id))method_getImplementation(set);
    method_setImplementation(set, imp_implementationWithBlock(^(id self, NSHTTPCookie *cookie) {
        use(self, true, ^id { keep(self, @selector(setCookie:), cookie); return nil; });
    }));
    // Studio deletes the sign-in after any login that failed. A new one replaces it anyway.
    method_setImplementation(class_getInstanceMethod(class, @selector(deleteCookie:)),
                             imp_implementationWithBlock(^(id self, NSHTTPCookie *cookie) {}));
}
