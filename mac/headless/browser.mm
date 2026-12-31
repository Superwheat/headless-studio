// Loaded only for --sign-in. Use Studio's own "Sign in" button and URL
// handler. The browser has a private pipe, never a Launch Services association.
#include "qt.h"
#include <new>
#include <unistd.h>

extern void mouse(QEvent *, int, const CGPoint &, const CGPoint &, int, int, int)
    __asm__("__ZN11QMouseEventC1EN6QEvent4TypeERK7QPointFS4_N2Qt11MouseButtonE6QFlagsIS6_ES7_INS5_16KeyboardModifierEE");
extern bool openUrl(const void *) __asm__("__ZN16QDesktopServices7openUrlERK4QUrl");
extern Shared<1> encoded(const void *, int)
    __asm__("__ZNK4QUrl9toEncodedE12QUrlTwoFlagsINS_19UrlFormattingOptionENS_25ComponentFormattingOptionEE");
extern void url(void *, const Array &, int) __asm__("__ZN4QUrlC1ERK7QStringNS_11ParsingModeE");
extern void fileOpen(QEvent *, const void *) __asm__("__ZN14QFileOpenEventC1ERK4QUrl");

// Qt takes ownership of the events constructed in this storage.
static QEvent *event() { return (QEvent *)::operator new(256); }

static QObject *loginPage() {
    static const char16_t page[] = u"rplg_sabuiltin_LoginPage.rbxm_LoginPage";
    auto widgets = QApplication::allWidgets();
    for (int i = widgets.d->begin; i < widgets.d->end; i++) {
        auto object = widgets.d->items[i];
        if (strcmp(object->metaObject()->className(), "RBX::Studio::QEngineWidget")) continue;
        Array name = object->objectName();
        if (name.d->size * 2 == sizeof(page)-2 && !memcmp(name.bytes(), page, sizeof(page)-2))
            return object;
    }
    return nullptr;
}

extern "C" bool reniumLogin() {
    static uint64_t next;
    if (clock_gettime_nsec_np(CLOCK_MONOTONIC) > next) {
        static int step;
        next = clock_gettime_nsec_np(CLOCK_MONOTONIC) + 1000000000;
        if (auto page = loginPage()) {
            if (!step++) return true;
            // Move, press and release on separate frames. The 800 x 600
            // offscreen desktop starts the login page at (17, 27).
            int type = step == 2 ? 5 : step == 3 ? 2 : 3;
            next = type == 3 ? UINT64_MAX : clock_gettime_nsec_np(CLOCK_MONOTONIC) + 150000000;
            auto msg = event();
            mouse(msg, type, {383, 248}, {400, 275}, type == 5 ? 0 : 1, type == 2, 0);
            QCoreApplication::postEvent(page, msg, 0);
        }
    }
    return next != UINT64_MAX;
}

static bool browse(const void *request) {
    auto page = encoded(request, 0);
    NSString *s = [[NSString alloc] initWithBytes:page.bytes() length:page.d->size encoding:NSUTF8StringEncoding];
    NSURL *target = [NSURL URLWithString:s];
    if (![target.scheme isEqualToString:@"https"] || ![target.host hasSuffix:@".roblox.com"]) return false;
    fputs("ReniumBrowserWaiting\n", stderr);
    if (dprintf(3, "%.*s\n", page.d->size, page.bytes()) < 0) {
        fputs("ReniumBrowserFailed\n", stderr);
        return false;
    }
    [NSThread detachNewThreadWithBlock:^{
        char *line = nullptr;
        size_t n = 0;
        if (getline(&line, &n, stdin) > 0 && !strncmp(line, "roblox-studio-auth:", 19)) {
            // The helper may stay open after answering. Report only the handoff.
            fputs("ReniumBrowserAnswered\n", stderr);
            void *reply;
            url(&reply, utf8(line, (int)strcspn(line, "\r\n")), 0);
            auto msg = event();
            fileOpen(msg, &reply);
            QCoreApplication::postEvent((QObject *)QCoreApplication::self, msg, 0);
        } else {
            fputs("ReniumBrowserFailed\n", stderr);
        }
        free(line);
    }];
    return true;
}

__attribute__((used, section("__DATA,__interpose")))
static const struct { decltype(&openUrl) use, orig; } browser = { browse, openUrl };
