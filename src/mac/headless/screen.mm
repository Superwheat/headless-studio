// Read the actual frame after Studio presents it. No desktop or screen recording.
#include "qt.h"
#include "png.h"
#import <AppKit/AppKit.h>
#import <QuartzCore/CAMetalLayer.h>
#import <Metal/Metal.h>
#include <algorithm>
#include <atomic>
#include <memory>
#include <mutex>
#include <vector>

extern "C" NSMutableDictionary *views;
extern bool emitFile(NSData *, NSString *, uint64_t);
extern void replyTo(NSNumber *, NSDictionary *);
extern void startSound(unsigned long long);
extern bool endSound(unsigned long long, uint64_t);
struct QSize { int w, h; };
struct QWidget : QObject {
    static QWidget *find(unsigned long long);
    void setFixedSize(int, int);
    QSize minimumSize() const;
    QSize maximumSize() const;
    void activateWindow();
    Array windowTitle() const;
    bool isVisibleTo(const QWidget *) const;
    int length(int which) const __asm__("__ZNK7QWidget6metricEN12QPaintDevice17PaintDeviceMetricE"); // 1 the width, 2 the height
};

struct Writes {
    dispatch_group_t group = dispatch_group_create();
    std::atomic<bool> failed{false};
    id<MTLCommandQueue> queue = nil;
    ~Writes() { dispatch_release(group); [queue release]; }
};

struct Shot {
    CAMetalLayer *layer;
    unsigned long long id;
    unsigned frames, interval, linger, timeout;
    bool draw, sound, panel, progress;
    uint64_t start, first = 0;
    unsigned count = 0, skip = 2;
    bool finish = false, loaded = false;
    std::shared_ptr<Writes> writes = std::make_shared<Writes>();
};
static std::mutex guard;
static std::vector<Shot> shots;
// The host restores one viewport at a time and waits at most a second for it.
struct Restore {
    const void *layer;
    unsigned width, height, left;
    unsigned long long id;
};
static Restore restore;
static std::atomic<uint64_t> restoreUntil;
enum Phase { Idle, Preparing, Recording };
static std::atomic<Phase> recording;
static std::atomic<bool> loading, still;
static std::atomic<const void *> serverLayer;
std::atomic<bool> fullRate;
std::atomic<unsigned> picturesAsked; // how many pictures so far
// The game's own screenshot is a picture too, but not one of these.
bool preparingCapture(bool screenshot) { return recording == Preparing || (screenshot && recording == Idle); }
bool loadingCapture() { return loading; }
bool stillCapture() { return still; }
static void updateRecording() {
    fullRate = std::any_of(shots.begin(), shots.end(), [](const Shot &s) {
        return !s.draw && s.frames > 1 && !s.interval && s.layer != serverLayer;
    });
    still = !shots.empty() && std::all_of(shots.begin(), shots.end(), [](const Shot &s) { return !s.draw && s.frames < 2; });
    loading = std::any_of(shots.begin(), shots.end(), [](const Shot &s) { return !s.first; });
    // Studio may finish the lighting at once for a waiting picture, but not in the middle of a film.
    bool film = std::any_of(shots.begin(), shots.end(), [](const Shot &s) { return !s.draw && s.count; });
    recording = shots.empty() ? Idle : loading && !film ? Preparing : Recording;
}
static uint64_t now() { return clock_gettime_nsec_np(CLOCK_MONOTONIC) / NSEC_PER_MSEC; }

// What view.mm saw before the frame now being drawn, in the main view and in
// the Solo server's. Without the adapter the host has already asked for the
// content queue.
std::atomic<unsigned> scenes[2]{{SceneLoaded}, {SceneLoaded}};
// As in headless.rs, the default allows a minute without a change in the queue.
static bool due(const Shot &s, unsigned scene, uint64_t time) {
    bool loading = s.progress && (scene & (SceneChanging | ScenePending)) &&
        time < s.start + (scene & SceneStalled ? 60000 : 180000);
    return scene & SceneLoaded || (!loading && time >= s.start + s.timeout) || (s.progress && scene & (SceneAway | SceneEndless)) ||
        (scene & SceneStill && (s.panel || !(scene & ScenePending)));
}

// Game screenshots and host recordings can overlap on several viewports.
static std::atomic<uint64_t> drawUntil;
void retainRenderer(unsigned ms) {
    auto until = now() + ms, previous = drawUntil.load();
    while (previous < until && !drawUntil.compare_exchange_weak(previous, until)) {}
}
// A test can keep the device warm for a long capture timeout. Match the
// Windows grace period on Stop. Active recordings still own the renderer.
void endTestRendering() {
    auto until = now() + 10000, previous = drawUntil.load();
    while (previous > until && !drawUntil.compare_exchange_weak(previous, until)) {}
}
bool rendererIdle() { return !recording && now() >= std::max(drawUntil.load(), restoreUntil.load()); }
void releaseRenderer() { drawUntil = 0; }

// Each floating dock and its embedded QEngineWidget share an object name. A
// panel is asked for by the start of that, which tells its side, and its title.
static NSString *viewport(NSString *panel, bool server = false) {
    if (!panel.length) return server ? @"PlaySoloServerView" : @"QEngineWidget";
    NSString *name = nil;
    auto split = [panel rangeOfString:@"_"].location + 1;
    auto side = [panel substringToIndex:split], title = [panel substringFromIndex:split];
    auto widgets = QApplication::allWidgets();
    for (int i = widgets.d->begin; i < widgets.d->end; i++) {
        auto w = (QWidget *)widgets.d->items[i];
        if (strcmp(w->metaObject()->className(), "Qtitan::DockWidgetPanel") ||
            !w->isVisibleTo(nullptr) || ![string(w->windowTitle()) isEqualToString:title] ||
            ![string(w->objectName()) hasPrefix:side]) continue;
        if (name) return nil;
        name = string(w->objectName());
    }
    return name;
}

static QWidget *widgetNamed(NSString *name) {
    for (NSNumber *key in views) {
        auto widget = QWidget::find(key.unsignedLongLongValue);
        if (widget && [string(widget->objectName()) isEqualToString:name]) return widget;
    }
    return nullptr;
}

QObject *viewportOf(NSString *panel) { return widgetNamed(viewport(panel)); }

bool fixedViewport(bool server, unsigned &w, unsigned &h) {
    auto widget = widgetNamed(viewport(nil, server));
    if (!widget) return false;
    auto lo = widget->minimumSize(), hi = widget->maximumSize();
    if (lo.w != hi.w || lo.h != hi.h) return false;
    w = lo.w;
    h = lo.h;
    return true;
}

bool soloServerVisible() {
    auto w = widgetNamed(viewport(nil, true));
    return w && w->isVisibleTo(nullptr);
}

// A modal or a plugin can leave the game's viewport without keyboard
// focus. Studio listens to controllers only in the focused viewport.
extern void giveFocus(QWidget *, int) __asm__("__ZN7QWidget8setFocusEN2Qt11FocusReasonE");
extern QObject *focusWidget() __asm__("__ZN12QApplication11focusWidgetEv");
QObject *focusViewport(NSString *panel) {
    auto widget = (QWidget *)viewportOf(panel);
    if (widget && focusWidget() != widget) {
        widget->activateWindow();
        giveFocus(widget, 7); // Qt::OtherFocusReason
    }
    return widget;
}

// Offscreen Qt gives the keyboard to every part of a window that appears, and to
// nobody when that part goes. A game lets go of the keys held in it then. Give it
// to the whole window.
struct QWindow {
    QWindow *parent() const;
};
extern void takeKeyboard(QWindow *, int)
    __asm__("__ZN22QWindowSystemInterface21handleWindowActivatedINS_15DefaultDeliveryEEEvP7QWindowN2Qt11FocusReasonE");
static void takeWhole(QWindow *window, int reason) {
    while (window && window->parent()) window = window->parent();
    takeKeyboard(window, reason);
}
__attribute__((used, section("__DATA,__interpose")))
static const struct { decltype(&takeKeyboard) use, orig; } keyboard = { takeWhole, takeKeyboard };

#ifdef RENIUM_LAZY_VIEW
// Studio allows either side of a simulated screen to be up to four times
// the desktop's longer side. Qt offscreen reports 800 by 600, so Studio
// silently drops sizes above 3200. Allow the simulator's full 7680 by 4320.
extern QSize screenSize(const QScreen *) __asm__("__ZNK7QScreen4sizeEv");
static QSize desktopSize(const QScreen *) { return {1920, 1080}; }
__attribute__((used, section("__DATA,__interpose")))
static const struct { decltype(&screenSize) use, orig; } desktop = { desktopSize, screenSize };
#endif

// The answer to a capture that has all its frames, or that gets no more.
static std::vector<Shot>::iterator answer(std::vector<Shot>::iterator it, size_t width, size_t height, uint64_t time) {
    Shot &s = *it;
    auto last = s.interval ? s.interval : 1000u / 60;
    bool sound = s.sound && endSound(s.id, s.count ? time - s.first + last : 0);
    retainRenderer(s.linger);
    dispatch_group_wait(s.writes->group, DISPATCH_TIME_FOREVER);
    NSString *error = s.writes->failed ? @"could not write the captured frame"
        : !s.count ? @"the panel closed before its picture" : nil;
    NSDictionary *result = error ? @{@"error": error} : @{@"width": @(width), @"height": @(height),
        @"frames": @(s.count), @"ms": @(time - s.start), @"sound": @(sound), @"settled": @(s.loaded)};
    NSData *bytes = [NSJSONSerialization dataWithJSONObject:result options:0 error:nil];
    emitFile(bytes, [NSString stringWithFormat:@"shot-%llu.json", s.id], 0);
    [s.layer release];
    return shots.erase(it);
}

static bool panelShown(CAMetalLayer *layer) {
    for (NSNumber *key in views.allKeys) {
        if (((NSView *)views[key]).layer != layer) continue;
        auto widget = QWidget::find(key.unsignedLongLongValue);
        return widget && widget->isVisibleTo(nullptr);
    }
    return false;
}

NSDictionary *screen(NSDictionary *request) {
    bool server = [request[@"server"] boolValue], game = ![request[@"panel"] length];
    unsigned w = [request[@"width"] unsignedIntValue], h = [request[@"height"] unsignedIntValue], usual[2];
    sscanf(getenv("RENIUM_SIZE"), "%ux%u", usual, usual + 1);
#ifdef RENIUM_LAZY_VIEW
    extern bool enableRenderer(bool);
    if (request[@"capture"]) {
        extern bool pictureSize(bool, unsigned &, unsigned &);
        if (!fitsMetal(usual[0], usual[1]))
            return @{@"error": @"Studio cannot draw this viewport in Metal. Start with a smaller --size."};
        if (game && !pictureSize(server, w, h))
            return @{@"error": @"Studio cannot draw this simulated screen in Metal. Set a smaller device resolution."};
        if (game && !fitsMetal(w ? w : usual[0], h ? h : usual[1]))
            return @{@"error": @"Studio cannot draw a picture this large in Metal. Choose a smaller size."};
        // The one there may be about to be released.
        retainRenderer(1000);
        if (!enableRenderer(server)) return @{@"error": @"Studio could not start Metal"};
    }
#endif
    std::unique_lock<std::mutex> lock(guard);
    // Nothing more is drawn of a panel that has closed. A film of it is what it has.
    if (request[@"closed"]) {
        for (auto it = shots.begin(); it != shots.end();) {
            if (!it->panel || panelShown(it->layer)) { ++it; continue; }
            auto size = it->layer.drawableSize;
            it = answer(it, size.width, size.height, now());
        }
        updateRecording();
        return @{};
    }
    if (NSArray *ids = request[@"finish"]) {
        NSUInteger found = 0;
        // A closed panel will never present another frame after a timeout.
        for (auto it = shots.begin(); it != shots.end();) {
            if ([ids containsObject:@(it->id)]) {
                ++found;
                if (request[@"discard"]) {
                    if (it->sound) endSound(it->id, 0);
                    [it->layer release];
                    it = shots.erase(it);
                    continue;
                }
                it->finish = true;
            }
            ++it;
        }
        updateRecording();
        if (found != ids.count) return @{@"error": @"the capture has ended"};
        return @{};
    }
    auto name = viewport(request[@"panel"], server);
    Restore resized{};
    for (NSNumber *key in views.allKeys) {
        NSView *view = views[key];
        bool capture = request[@"capture"];
        if (capture && ![view.layer isKindOfClass:CAMetalLayer.class]) continue;
        auto widget = QWidget::find(key.unsignedLongLongValue);
        if (!widget || ![string(widget->objectName()) isEqualToString:name]) continue;
        auto layer = (CAMetalLayer *)view.layer;
        if (!w) w = game ? usual[0] : widget->length(1);
        if (!h) h = game ? usual[1] : widget->length(2);
        auto size = NSMakeSize(w, h), current = view.bounds.size;
        // Pictures taken at once share their frames and the size of the first.
        bool keep = [request[@"keep"] boolValue] ||
            std::any_of(shots.begin(), shots.end(), [&](const Shot &s) { return s.layer == layer && (!s.draw || !capture); });
        if (keep && current.width >= 1 && current.height >= 1) {
            w = current.width;
            h = current.height;
        } else if (!NSEqualSizes(current, size)) {
            [view setFrameSize:size];
            [view setBoundsSize:size];
            if (game || widget->length(1) != (int)w || widget->length(2) != (int)h) widget->setFixedSize(w, h);
            if (!capture && [layer isKindOfClass:CAMetalLayer.class]) {
                resized = {layer, w, h, 2, [request[@"id"] unsignedLongLongValue]};
            }
        }
#ifdef RENIUM_LAZY_VIEW
        extern void rememberSize(bool, unsigned, unsigned, bool);
        if (game) rememberSize(server, w, h, capture);
        extern void keepDrawn(void *);
        if (server && capture) keepDrawn(widget);
#endif
        if (!capture) continue;
        layer.framebufferOnly = NO;
        if (server) serverLayer = layer;
        // A closed panel's address must not match a new layer while a shot is pending.
        shots.push_back({[layer retain], [request[@"id"] unsignedLongLongValue], [request[@"frames"] unsignedIntValue],
                         [request[@"interval"] unsignedIntValue], [request[@"linger"] unsignedIntValue],
                         [request[@"timeout"] unsignedIntValue], (bool)[request[@"draw"] boolValue],
                         (bool)[request[@"sound"] boolValue], [request[@"panel"] length] != 0,
                         (bool)[request[@"progress"] boolValue], now()});
        ++picturesAsked;
        updateRecording();
        return @{@"sized": @(game && (w != usual[0] || h != usual[1]))};
    }
    if (resized.layer) {
#ifdef RENIUM_LAZY_VIEW
        extern unsigned restoreFrames(bool);
        lock.unlock(); // Scripts can run as the camera changes.
        resized.left = restoreFrames(server);
        if (!resized.left) return @{};
        lock.lock();
#endif
        restore = resized;
        restoreUntil = now() + 1000;
        return nil; // presented answers once the layout has caught up.
    }
    return request[@"capture"] ? @{@"error": @"Studio has no unique viewport for that capture"} : @{};
}

// The graphics card brings the frame into ordinary memory. In a texture the pixels lie in its own
// order, and the processor took 29 ms to read one of 1920x1080 from there.
static id<MTLBuffer> copyPixels(id<MTLTexture> tex, Writes &writes) {
    if (tex.framebufferOnly ||
        (tex.pixelFormat != MTLPixelFormatBGRA8Unorm && tex.pixelFormat != MTLPixelFormatBGRA8Unorm_sRGB))
        return nil;
    if (!writes.queue) writes.queue = [tex.device newCommandQueue];
    size_t w = tex.width, h = tex.height;
    id<MTLBuffer> pixels = [[tex.device newBufferWithLength:w*h*4 options:MTLResourceStorageModeShared] autorelease];
    if (!pixels) return nil;
    auto work = [writes.queue commandBuffer];
    auto copy = [work blitCommandEncoder];
    [copy copyFromTexture:tex sourceSlice:0 sourceLevel:0 sourceOrigin:MTLOriginMake(0,0,0) sourceSize:MTLSizeMake(w,h,1)
                 toBuffer:pixels destinationOffset:0 destinationBytesPerRow:w*4 destinationBytesPerImage:w*h*4];
    [copy endEncoding];
    [work commit];
    [work waitUntilCompleted];
    return work.status == MTLCommandBufferStatusCompleted ? pixels : nil;
}

static NSData *picture(id<MTLBuffer> pixels, size_t w, size_t h) {
    if (!pixels) return nil;
    // Only the pages that the picture reaches are ever there.
    NSMutableData *data = [NSMutableData dataWithLength:png::room(w, h)];
    auto start = (uint8_t *)data.mutableBytes;
    data.length = png::write((const uint8_t *)pixels.contents, w, h, start) - start;
    return data;
}

static void presented(id<CAMetalDrawable> frame, unsigned scene, uint64_t until) {
    const uint64_t drawn = clock_gettime_nsec_np(CLOCK_REALTIME);
    std::lock_guard<std::mutex> lock(guard);
    auto tex = frame.texture;
    auto time = now();
    // Without an explicit layout the first frame sizes the camera, the next the GUI.
    if (until && until == restoreUntil) {
        if (time >= until) restoreUntil = 0;
        else if (frame.layer == restore.layer && tex.width == restore.width && tex.height == restore.height && !--restore.left) {
            restoreUntil = 0;
            replyTo(@(restore.id), @{});
        }
    }
    // Copy before Metal recycles the drawable. Bound the outstanding encodes
    // so a slow destination cannot leave a whole movie in memory.
    static dispatch_semaphore_t slots = dispatch_semaphore_create(2);
    for (auto it = shots.begin(); it != shots.end();) {
        Shot &s = *it;
        // Metal can present before the player GUI has been laid out.
        if (s.layer != frame.layer) { ++it; continue; }
        if (s.skip) { --s.skip; ++it; continue; }
        if (time < s.start + 40 || (!s.first && !s.finish && !due(s, scene, time)) || (s.first && !s.draw && !s.finish &&
            time < s.first + (uint64_t)s.count * s.interval)) {
            ++it;
            continue;
        }
        if (!s.first) {
            s.first = time;
            s.loaded = (scene & (SceneLoaded | SceneLost)) == SceneLoaded;
            if (s.sound) startSound(s.id);
        }
        auto writes = s.writes;
        if (!s.draw) {
            NSString *file = [NSString stringWithFormat:@"shot-%llu-%u.png", s.id, s.count];
            dispatch_semaphore_wait(slots, DISPATCH_TIME_FOREVER);
            auto pixels = copyPixels(tex, *writes);
            size_t w = tex.width, h = tex.height;
            dispatch_group_async(writes->group, dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
                @autoreleasepool {
                    if (!emitFile(picture(pixels, w, h), file, drawn)) writes->failed = true;
                }
                dispatch_semaphore_signal(slots);
            });
        }
        s.count++;
        if (!writes->failed && !s.finish && (s.count < s.frames || (s.draw && time - s.first < s.interval))) {
            ++it;
            continue;
        }
        it = answer(it, tex.width, tex.height, time);
    }
    updateRecording();
}

extern "C" void reniumDrawable(id<CAMetalDrawable> frame) {
    auto until = restoreUntil.load();
    if (!recording.load() && !until) return;
    unsigned seen = scenes[frame.layer == serverLayer];
    [frame addPresentedHandler:^(id<MTLDrawable> drawable) {
        @autoreleasepool { presented((id<CAMetalDrawable>)drawable, seen, until); }
    }];
}
