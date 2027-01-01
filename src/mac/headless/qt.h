// Studio ships Qt 5 without headers. Return implicitly shared strings and
// lists indirectly, just as Qt does, and release them through the same library.
// A copy would not count as an owner, so the linker finds none.
#pragma once
#import <Foundation/Foundation.h>
extern void disposeList(void *) __asm__("__ZN9QListData7disposeEPNS_4DataE");
extern void disposeArray(void *, size_t, size_t) __asm__("__ZN10QArrayData10deallocateEPS_mm");
inline bool lastRef(int *ref) {
    return __atomic_load_n(ref, __ATOMIC_RELAXED) != -1 && __atomic_sub_fetch(ref, 1, __ATOMIC_ACQ_REL) == 0;
}
template<size_t width> struct Shared {
    struct Data { int ref, size, alloc; long offset; } *d;
    Shared(const Shared &);
    ~Shared() { if (lastRef(&d->ref)) disposeArray(d, width, alignof(Data)); }
    const char *bytes() const { return (char *)d + d->offset; }
};
using Array = Shared<2>;
inline NSString *string(const Array &a) {
    return [NSString stringWithCharacters:(const unichar *)a.bytes() length:a.d->size];
}
struct QMetaObject {
    const char *className() const;
    struct Connection {
        void *handle;
        Connection(const Connection &);
        ~Connection();
    };
};
struct QObject {
    virtual const QMetaObject *metaObject() const;
    virtual void *qt_metacast(const char *);
    Array objectName() const;
    static bool disconnect(const QMetaObject::Connection &);
};
struct Widgets {
    struct List { int ref, alloc, begin, end; QObject *items[1]; } *d;
    explicit Widgets(List *d) : d(d) {}
    Widgets(const Widgets &);
    ~Widgets() { if (lastRef(&d->ref)) disposeList(d); }
};
struct QApplication { static Widgets allWidgets(); static QObject *activePopupWidget(); };
struct QScreen {
    double physicalDotsPerInch() const, devicePixelRatio() const;
};
struct QGuiApplication { static QScreen *primaryScreen(); };
struct QEvent;
struct QCoreApplication {
    static QCoreApplication *self;
    static void postEvent(QObject *, QEvent *, int);
};
// Studio's light grid takes one row in a Metal texture per 32 by 32
// screen tile. A taller texture aborts the process during validation.
inline bool fitsMetal(unsigned w, unsigned h) {
    return ((w + 31) / 32) * ((h + 31) / 32) <= 16384;
}

// What view.mm tells screen.mm about the view while a picture waits.
enum : unsigned { SceneLoaded = 1, SceneStill = 2, ScenePending = 4, SceneChanging = 8, SceneStalled = 16, SceneAway = 32, SceneLost = 64, SceneEndless = 128 };
extern Array utf8(const char *, int) __asm__("__ZN7QString15fromUtf8_helperEPKci");
