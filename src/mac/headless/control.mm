// Requests for the Studio editor run on the same thread as its Qt actions.
#include "qt.h"
#import <AppKit/AppKit.h>
#import <GameController/GameController.h>
#import <objc/runtime.h>
#include <algorithm>
#include <atomic>
#include <climits>
#include <fcntl.h>
#include <initializer_list>
#include <libproc.h>
#include <mach/mach_time.h>
#include <map>
#include <mutex>
#include <new>
#include <signal.h>
#include <string>
#include <sys/file.h>
#include <sys/stat.h>
#include <utility>
#include <vector>

struct QAction : QObject {
    static const QMetaObject staticMetaObject;
    enum ActionEvent { Trigger };
    bool isEnabled() const;
    void setEnabled(bool);
    bool isChecked() const;
    bool isCheckable() const;
    bool isSeparator() const;
    bool isVisible() const;
    void setVisible(bool);
    QObject *menu() const;
    Array text() const;
    Array toolTip() const;
    void activate(ActionEvent);
};
extern Widgets actions(QObject *) __asm__("__ZNK7QWidget7actionsEv");
extern bool shown(const QObject *, const QObject *) __asm__("__ZNK7QWidget11isVisibleToEPKS_");
extern void key(QEvent *, int, int, int, const Array &, bool, unsigned short)
    __asm__("__ZN9QKeyEventC1EN6QEvent4TypeEi6QFlagsIN2Qt16KeyboardModifierEERK7QStringbt");
extern QObject *findChild(const void *, const Array &, const QMetaObject &, int)
    __asm__("__Z20qt_qFindChild_helperPK7QObjectRK7QStringRK11QMetaObject6QFlagsIN2Qt15FindChildOptionEE");

static QAction *action(const char *id) {
    auto name = utf8(id, (int)strlen(id));
    auto widgets = QApplication::allWidgets();
    for (int i = widgets.d->begin; i < widgets.d->end; i++) {
        auto a = (QAction *)findChild(widgets.d->items[i], name, QAction::staticMetaObject, 1);
        if (a) return a;
    }
    return nullptr;
}

struct QAbstractButton : QObject {
    static const QMetaObject staticMetaObject;
    void click();
    Array text() const;
};
struct QPushButton : QAbstractButton { bool isDefault() const; };
struct QLabel : QObject {
    static const QMetaObject staticMetaObject;
    Array text() const;
};
struct QDialogButtonBox : QObject {
    static const QMetaObject staticMetaObject;
    Widgets buttons() const;
    int buttonRole(QAbstractButton *) const;
    int standardButton(QAbstractButton *) const;
};
extern QObject *modal() __asm__("__ZN12QApplication17activeModalWidgetEv");
extern void plainEvent(QEvent *, int) __asm__("__ZN6QEventC1ENS_4TypeE");
extern bool closeWidget(QObject *) __asm__("__ZN7QWidget5closeEv");
extern int startTimer(QObject *, int, int) __asm__("__ZN7QObject10startTimerEiN2Qt9TimerTypeE");
extern void findChildren(const void *, const Array &, const QMetaObject &, Widgets *, int)
    __asm__("__Z23qt_qFindChildren_helperPK7QObjectRK7QStringRK11QMetaObjectP5QListIPvE6QFlagsIN2Qt15FindChildOptionEE");
// A null string stands for any name, an empty one for none.
extern Widgets::List noWidgets __asm__("__ZN9QListData11shared_nullE");

// A box of Studio's, which nobody sees. The driver prints what it says and
// answers it, or lets the caller choose where it is about a plugin's rights.
static std::vector<QAbstractButton *> choices;
struct QFileDialog;
static void chooseFiles(QFileDialog *);
static void tellDriver(NSDictionary *told) {
    auto path = [NSHomeDirectory() stringByAppendingPathComponent:@"boxes"].fileSystemRepresentation;
    auto line = told ? [NSJSONSerialization dataWithJSONObject:told options:0 error:nil] : nil;
    auto text = (line ? std::string((const char *)line.bytes, line.length) : "null") + '\n';
    // The driver takes the file away to read it. A question written into it after that would never be answered.
    for (bool taken = true; taken;) {
        int file = open(path, O_WRONLY | O_APPEND | O_CREAT | O_CLOEXEC, 0600);
        if (file < 0) return;
        flock(file, LOCK_EX);
        struct stat ours, there;
        taken = !fstat(file, &ours) && (stat(path, &there) || ours.st_ino != there.st_ino);
        if (!taken) write(file, text.data(), text.size());
        close(file);
    }
}
// Where a script of a test stands still, or nil once none does.
void tellStands(NSDictionary *at) { tellDriver(@{@"stands": at ?: (id)NSNull.null}); }
static void tellBox(QObject *dialog) {
    bool known = false;
    for (auto type : {"QMessageBox", "RbxQt::DEPRECATED_PopupMessageBox", "RESTRICTED_RuiDialog", "PluginPermissionDialog"})
        known |= dialog->qt_metacast(type) != nullptr;
    if (!known) return;
    auto lines = [NSMutableArray array], names = [NSMutableArray array];
    Widgets labels{&noWidgets}, buttons{&noWidgets};
    findChildren(dialog, utf8(nullptr, 0), QLabel::staticMetaObject, &labels, 1);
    findChildren(dialog, utf8(nullptr, 0), QAbstractButton::staticMetaObject, &buttons, 1);
    for (int i = labels.d->begin; i < labels.d->end; i++) {
        auto text = string(((QLabel *)labels.d->items[i])->text());
        if (text.length) [lines addObject:text];
    }
    auto box = (QDialogButtonBox *)findChild(dialog, utf8(nullptr, 0), QDialogButtonBox::staticMetaObject, 1);
    int standard = 0, chosen = -1;
    for (int i = buttons.d->begin; i < buttons.d->end; i++) {
        auto button = (QAbstractButton *)buttons.d->items[i];
        if (string(button->text()).length && !button->qt_metacast("QCheckBox")) choices.push_back(button);
    }
    // As on Windows. The roles are Accept, Reject, Destructive, Action, Help, Yes, No, Reset and Apply.
    static constexpr int places[] = {2, 6, 3, 5, 8, 1, 4, 0, 7};
    auto rank = [&](QAbstractButton *b) { return box ? places[box->buttonRole(b) % 9u] : 0; };
    std::stable_sort(choices.begin(), choices.end(), [&](auto a, auto b) { return rank(a) < rank(b); });
    for (auto button : choices) {
        int kind = box ? box->standardButton(button) : 0;
        standard += kind != 0;
        // "Try Again" would ask for ever.
        if (button->qt_metacast("QPushButton") && ((QPushButton *)button)->isDefault() && kind != 0x80000) chosen = (int)names.count;
        [names addObject:string(button->text())];
    }
    // Buttons that Qt named are no choice of Studio's own, but in this one they are.
    if (dialog->qt_metacast("RESTRICTED_RuiDialog")) standard = 0;
    tellDriver(@{@"text": lines, @"buttons": names, @"standard": @(standard != 0), @"default": @(chosen)});
}

// The driver's answer, -1 for none of the buttons.
static bool answered(long &button) {
    @autoreleasepool {
        auto file = [NSHomeDirectory() stringByAppendingPathComponent:@"answer"];
        auto text = [NSString stringWithContentsOfFile:file encoding:NSUTF8StringEncoding error:nil];
        if (!text) return false;
        unlink(file.fileSystemRepresentation);
        button = text.integerValue;
        return true;
    }
}

// While a plugin works on and on, Studio's main thread can't ask about it. A thread
// starts a program with a window of its own for that, whose exit code is the button's
// number. Here that thread asks the driver.
static std::atomic<long> ending; // the exit code, -1 while the question is open
constexpr pid_t NOBODY = INT_MAX;
static bool isDialog(NSTask *task) { return [task.launchPath hasSuffix:@"/NativeDialog"]; }
extern "C" bool driverGone();
extern "C" bool testRemains();
static bool isOpen() {
    long button;
    if (ending < 0 && driverGone()) ending = 1; // Yes, stop it
    if (ending < 0 && answered(button)) ending = button + 1;
    return ending < 0;
}

// The server of a test means to give its players a second to close before it ends them. But as it closes
// itself, that wait is over at once, and what a player still does and prints is lost. So each has a
// second of its own time from the first of these calls, or until it rests for as long. See launch.rs.
struct Closing { uint64_t before, seen, at; };
static uint64_t workedBy(pid_t process) { // in ns, 0 once it has ended
    proc_taskinfo info;
    if (proc_pidinfo(process, PROC_PIDTASKINFO, 0, &info, sizeof info) != sizeof info) return 0;
    mach_timebase_info_data_t time;
    mach_timebase_info(&time);
    return (info.pti_total_user + info.pti_total_system) * time.numer / time.denom + 1;
}
static void letPlayersClose() {
    static std::mutex guard;
    static std::map<pid_t, Closing> closing;
    static uint64_t since;
    std::lock_guard<std::mutex> hold(guard);
    if (!since) {
        since = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
        pid_t ours[64]{};
        proc_listchildpids(getpid(), ours, sizeof ours);
        for (auto child : ours) {
            char name[64];
            if (child <= 0 || proc_name(child, name, sizeof name) <= 0 || strcmp(name, getprogname())) continue;
            auto worked = workedBy(child);
            closing[child] = {worked, worked, since};
        }
    }
    while (!closing.empty()) {
        auto now = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
        for (auto i = closing.begin(); i != closing.end();) {
            auto &player = i->second;
            auto worked = workedBy(i->first);
            if (worked > player.seen + NSEC_PER_SEC / 10) player.seen = worked, player.at = now;
            bool over = !worked || (now - since >= NSEC_PER_SEC &&
                (worked - player.before >= NSEC_PER_SEC || now - player.at >= NSEC_PER_SEC || now - since >= 300 * NSEC_PER_SEC));
            i = over ? closing.erase(i) : std::next(i);
        }
        if (!closing.empty()) usleep(5000);
    }
}
static int endDialog(pid_t process, int signal) {
    if (process != NOBODY) {
        if (signal == SIGKILL) letPlayersClose();
        return kill(process, signal);
    }
    ending = signal;
    tellDriver(nil);
    return 0;
}
__attribute__((used, section("__DATA,__interpose")))
static const struct { decltype(&kill) use, orig; } endings = { endDialog, kill };

template <class R> static void ofDialog(SEL name, R (*use)(NSTask *)) {
    auto method = class_getInstanceMethod(object_getClass([[[NSTask alloc] init] autorelease]), name);
    auto real = (R (*)(id, SEL))method_getImplementation(method);
    method_setImplementation(method, imp_implementationWithBlock(^(NSTask *task) {
        return isDialog(task) ? use(task) : real(task, name);
    }));
}
__attribute__((constructor)) static void askAboutPlugins() {
    @autoreleasepool {
        ofDialog<void>(@selector(launch), [](NSTask *task) {
            auto words = task.arguments; // title, text, how many buttons, and they
            ending = -1;
            tellDriver(@{@"text": [words subarrayWithRange:NSMakeRange(0, 2)], @"running": @YES,
                         @"buttons": [words subarrayWithRange:NSMakeRange(3, words.count - 3)]});
        });
        ofDialog<int>(@selector(processIdentifier), [](NSTask *) { return NOBODY; });
        ofDialog<BOOL>(@selector(isRunning), [](NSTask *) { return (BOOL)isOpen(); });
        ofDialog<void>(@selector(waitUntilExit), [](NSTask *) { while (isOpen()) usleep(20000); });
        ofDialog<int>(@selector(terminationStatus), [](NSTask *) { return (int)ending; });
    }
}

// What ends Studio, such as a lost graphics device, a damaged copy or no way to sign in, comes in an alert of
// macOS's own. It holds up the whole program until somebody clicks. Its one button is OK, and the driver prints
// what it says.
__attribute__((constructor)) static void answerAlerts() {
    @autoreleasepool {
        method_setImplementation(class_getInstanceMethod(NSAlert.class, @selector(runModal)),
                                 imp_implementationWithBlock(^(NSAlert *alert) {
            auto text = [@[alert.messageText, alert.informativeText] componentsJoinedByString:@" "];
            auto words = [text componentsSeparatedByCharactersInSet:NSCharacterSet.newlineCharacterSet];
            fprintf(stderr, "\nReniumAlert %s\n", [words componentsJoinedByString:@" "].UTF8String);
            return NSAlertFirstButtonReturn;
        }));
    }
}

static void answerBox(QObject *dialog) {
    long i = -1;
    if (!driverGone() && !answered(i)) return;
    auto buttons = std::exchange(choices, {});
    if ((size_t)i >= buttons.size()) return (void)closeWidget(dialog);
    // The box may have made others while the caller was choosing.
    Widgets still{&noWidgets};
    findChildren(dialog, utf8(nullptr, 0), QAbstractButton::staticMetaObject, &still, 1);
    for (int at = still.d->begin; at < still.d->end; at++)
        if (still.d->items[at] == buttons[i]) return buttons[i]->click();
    closeWidget(dialog);
}

// Studio may ask on Stop or when the game ends itself. Match just this
// prompt and use Qt's roles so the language and button order do not matter.
extern "C" void answerPrompts(QObject *receiver, QEvent *event) {
    static QObject *last, *asking;
    static QEvent *shown;
    auto dialog = modal();
    if (last != dialog) {
        last = dialog;
        // It went without an answer of ours.
        if (asking && !choices.empty()) tellDriver(nil);
        choices.clear();
        asking = nullptr;
        if (!dialog) return;
        // This can still be in the middle of show(). An answer before the
        // dialog's own event loop runs would leave that loop without an end.
        shown = (QEvent *)::operator new(64);
        plainEvent(shown, 1000);
        QCoreApplication::postEvent(dialog, shown, 0);
        return;
    }
    if (!dialog) return;
    if (dialog == asking) return answerBox(dialog);
    if (event != shown || receiver != dialog) return;
    shown = nullptr;
    if (dialog->qt_metacast("QFileDialog")) return chooseFiles((QFileDialog *)dialog);
    if (![string(dialog->objectName()) isEqualToString:@"SaveScriptChangePreferenceControllerDialogBox"]) {
        tellBox(asking = dialog);
        // The answer is read as an event comes, and before Studio has opened a place there may be none.
        startTimer(dialog, 100, 1);
        return;
    }
    auto box = (QDialogButtonBox *)findChild(dialog, utf8(nullptr, 0), QDialogButtonBox::staticMetaObject, 1);
    if (!box) return;
    auto home = @(getenv("RENIUM_EDIT_HOME"));
    bool keep = [NSFileManager.defaultManager fileExistsAtPath:[home stringByAppendingPathComponent:@"keep-scripts"]];
    auto buttons = box->buttons();
    for (int i = buttons.d->begin; i < buttons.d->end; i++) {
        auto b = (QAbstractButton *)buttons.d->items[i];
        if (box->buttonRole(b) != (keep ? 5 : 6)) continue; // YesRole, NoRole
        if (!keep) [[NSData data] writeToFile:[home stringByAppendingPathComponent:@"discarded-scripts"] atomically:NO];
        b->click();
        return;
    }
}

static QObject *popup() {
    auto menu = QApplication::activePopupWidget();
    return menu && !strcmp(menu->metaObject()->className(), "QMenu") ? menu : nullptr;
}

// As on Windows, Studio can leave the switch back to the Solo player
// disabled. Never enable the initial switch while the player is starting.
extern bool soloServerVisible();
static constexpr char soloSwitch[] = "simulationToggleAccuratePlaySoloAction";
static QAction *enabledAction(const char *id) {
    auto a = action(id);
    if (!a || a->isEnabled()) return a;
    if (strcmp(id, soloSwitch) || modal() || !soloServerVisible()) return nullptr;
    auto stop = action("simulationResetAction");
    if (!stop || !stop->isEnabled()) return nullptr;
    a->setEnabled(true);
    a = action(soloSwitch);
    return a && a->isEnabled() ? a : nullptr;
}

extern "C" void stopPlaying() {
    auto stop = enabledAction("simulationResetAction");
    if (!stop) stop = enabledAction("cleanupServersAndPlayersAction");
    if (stop) stop->activate(QAction::Trigger);
}

static void sendKey(QObject *w, int code, int modifiers, const Array &text) {
    auto event = (QEvent *)::operator new(128);
    key(event, 6, code, modifiers, text, false, 1);
    QCoreApplication::postEvent(w, event, 0);
}

// Submit through Studio's own command bar. Keep the system clipboard and
// the focus of the game or plugin panel out of the editor's key sequence.
static NSDictionary *commandBar(NSString *source, bool switchView) {
    if (switchView) {
        auto toggle = enabledAction(soloSwitch);
        if (!toggle) return @{@"waiting": @YES};
        toggle->activate(QAction::Trigger);
    }
    auto widgets = QApplication::allWidgets();
    for (int i = widgets.d->begin; i < widgets.d->end; i++) {
        auto w = widgets.d->items[i];
        if (![string(w->objectName()) isEqualToString:@"commandBarScriptEditor"]) continue;
#ifdef RENIUM_LAZY_VIEW
        extern void forgetCommands(void *);
        forgetCommands(w);
#endif
        sendKey(w, 'A', 0x04000000, utf8("a", 1));
        sendKey(w, 0, 0, utf8(source.UTF8String, (int)[source lengthOfBytesUsingEncoding:NSUTF8StringEncoding]));
        sendKey(w, 0x01000004, 0x04000000, utf8("", 0));
        return @{};
    }
    return @{@"error": @"Studio has no command bar"};
}

// Studio asks before it runs a command that calls a method of HttpService, say, and
// keeps under this name that a person chose "Always Continue". Whoever sends a command
// here has decided.
struct QVariant { uint64_t value; uint32_t type; ~QVariant(); };
extern QVariant setting(const void *, const Array &, const QVariant &) __asm__("__ZNK9QSettings5valueERK7QStringRK8QVariant");
static QVariant kept(const void *settings, const Array &name, const QVariant &other) {
    static const char16_t accept[] = u"rbxAlwaysAcceptDangerousCommands";
    constexpr int size = sizeof accept / sizeof *accept - 1;
    static const QVariant yes{1, 1};
    bool asked = name.d->size == size && !memcmp(name.bytes(), accept, size * sizeof *accept);
    return setting(settings, name, asked ? yes : other);
}
__attribute__((used, section("__DATA,__interpose")))
static const struct { decltype(&setting) use, orig; } acceptCommands = { kept, setting };

// The entries of a menu, with those of the menus behind them. A plugin can put a menu into several
// others and into itself: it is told once. `all` numbers them.
static NSArray *entries(QObject *menu, std::vector<QObject *> &told, std::vector<QAction *> &all) {
    told.push_back(menu);
    auto items = [NSMutableArray array];
    auto list = actions(menu);
    for (int i = list.d->begin; i < list.d->end; i++) {
        auto a = (QAction *)list.d->items[i];
        if (a->isSeparator() || !a->isVisible()) continue;
        auto number = @(all.size());
        all.push_back(a);
        auto behind = a->menu();
        bool first = behind && std::find(told.begin(), told.end(), behind) == told.end();
        id none = NSNull.null, checked = a->isCheckable() ? @(a->isChecked()) : none;
        id inner = first ? entries(behind, told, all) : behind ? @[] : none;
        [items addObject:@[number, string(a->text()), @(a->isEnabled()), checked, inner]];
    }
    return items;
}

// Studio adds plugin commands to the editor's actions even with no ribbon.
static NSDictionary *commands() {
    auto buttons = [NSMutableDictionary dictionary];
    auto widgets = QApplication::allWidgets();
    for (int i = widgets.d->begin; i < widgets.d->end; i++) {
        auto list = actions(widgets.d->items[i]);
        for (int j = list.d->begin; j < list.d->end; j++) {
            auto a = (QAction *)list.d->items[j];
            auto name = string(a->objectName());
            if (([name hasPrefix:@"user_"] || [name hasPrefix:@"cloud_"]) && !buttons[name])
                buttons[name] = @[string(a->text()), string(a->toolTip()), @(a->isEnabled()), @(a->isChecked())];
        }
    }
    std::vector<QObject *> told;
    std::vector<QAction *> all;
    auto menu = popup();
    return @{@"buttons": buttons, @"menu": menu ? entries(menu, told, all) : @[]};
}

// QMenu::clear deletes the entries that belong to a menu. In one that a plugin has put into itself its
// own entry is one of them, and Studio ended when that menu was put into another afterwards.
extern void clearMenu(QObject *) __asm__("__ZN5QMenu5clearEv");
extern QAction *ownEntry(const QObject *) __asm__("__ZNK5QMenu10menuActionEv");
extern void takeEntry(QObject *, QAction *) __asm__("__ZN7QWidget12removeActionEP7QAction");
static void clearOthers(QObject *menu) {
    takeEntry(menu, ownEntry(menu));
    clearMenu(menu);
}
__attribute__((used, section("__DATA,__interpose")))
static const struct { decltype(&clearMenu) use, orig; } keepOwnEntry = { clearOthers, clearMenu };

// Whenever a script opens or closes, Studio's docking library takes every tab out of the bar and puts
// them all back, with the bar's signals blocked. Qt laid out the whole bar at each of these steps, so
// closing 200 scripts took minutes. A bar that isn't visible is only marked for a layout, and here it
// gets one, at the end. The close buttons, which nobody can press here, would each still lay it out.
extern bool blockSignals(QObject *, bool) __asm__("__ZN7QObject12blockSignalsEb");
extern void setClosable(QObject *, bool) __asm__("__ZN7QTabBar15setTabsClosableEb");
extern int elideMode(const QObject *) __asm__("__ZNK7QTabBar9elideModeEv");
extern void setElideMode(QObject *, int) __asm__("__ZN7QTabBar12setElideModeEN2Qt13TextElideModeE");
extern bool visibleTo(const QObject *, const QObject *) __asm__("__ZNK7QWidget11isVisibleToEPKS_");
extern void setAttribute(QObject *, int, bool) __asm__("__ZN7QWidget12setAttributeEN2Qt15WidgetAttributeEb");
static const QMetaObject *documentTabs;
static QObject *rebuilt;
static void withoutButtons(QObject *bar, bool closable) {
    auto kind = bar->metaObject();
    if (!strcmp(kind->className(), "Qtitan::DockDocumentAreaTabBar")) {
        documentTabs = kind;
        closable = false;
    }
    setClosable(bar, closable);
}
static bool layOutOnce(QObject *object, bool block) {
    constexpr int visible = 15;
    if (block && !rebuilt && documentTabs && object->metaObject() == documentTabs && visibleTo(object, nullptr)) {
        bool blocked = blockSignals(object, true);
        if (!blocked) setAttribute(rebuilt = object, visible, false);
        return blocked;
    }
    if (!block && object == rebuilt) {
        setAttribute(std::exchange(rebuilt, nullptr), visible, true);
        setElideMode(object, elideMode(object));
    }
    return blockSignals(object, block);
}
__attribute__((used, section("__DATA,__interpose")))
static const struct { decltype(&setClosable) use, orig; } noButtons = { withoutButtons, setClosable };
__attribute__((used, section("__DATA,__interpose")))
static const struct { decltype(&blockSignals) use, orig; } oneLayout = { layOutOnce, blockSignals };

// Tells the host that menus are open. A plugin can open one over another, or the same one again.
extern QAction *showMenu(QObject *, const struct Pixel &, QAction *) __asm__("__ZN5QMenu4execERK6QPointP7QAction");
// What a request chose from the menu, and Qt's count for it, whose second number is 0 once it is gone.
extern int *countOf(const QObject *) __asm__("__ZN15QtSharedPointer20ExternalRefCountData9getAndRefEPK7QObject");
static QAction *picked;
static int *pickedCount;
static QAction *noteMenu(QObject *menu, const Pixel &at, QAction *first) {
    static std::vector<QObject *> open;
    auto file = std::string(getenv("HOME")) + "/menu";
    if (open.empty()) ::close(::open(file.c_str(), O_CREAT | O_WRONLY, 0600));
    // Qt never ends an earlier call for the same menu, nor anything that waits below that.
    for (auto earlier : open)
        if (earlier == menu) {
            closeWidget(menu);
            break;
        }
    open.push_back(menu);
    auto chosen = showMenu(menu, at, first);
    if (auto count = std::exchange(pickedCount, nullptr)) {
        if (count[1]) chosen = picked;
        if (!__atomic_sub_fetch(count, 1, __ATOMIC_ACQ_REL)) ::operator delete(count);
    }
    open.pop_back();
    if (open.empty()) unlink(file.c_str());
    return chosen;
}
// As a click elsewhere does.
static void leaveMenus() {
    for (int i = 0; i < 1000; i++) {
        auto menu = popup();
        if (!menu) return;
        closeWidget(menu);
    }
}
__attribute__((used, section("__DATA,__interpose")))
static const struct { decltype(&showMenu) use, orig; } openMenus = { noteMenu, showMenu };

extern void recoverBeforePlay(int clients = 0);
#ifdef RENIUM_LAZY_VIEW
// StudioTestService starts a plugin's test through the same actions as the driver.
extern bool testTaken(bool press = false);
static bool startsTest(NSString *name) {
    return [name isEqualToString:@"simulationPlayAction"] || [name isEqualToString:@"simulationRunAction"];
}
extern void activate(QAction *, QAction::ActionEvent) __asm__("__ZN7QAction8activateENS_11ActionEventE");
static void activateWithRecovery(QAction *a, QAction::ActionEvent event) {
    if (event == QAction::Trigger && startsTest(string(a->objectName()))) recoverBeforePlay();
    activate(a, event);
}
__attribute__((used, section("__DATA,__interpose")))
static const struct { decltype(&activate) use, orig; } withRecovery = { activateWithRecovery, activate };
#endif
static NSDictionary *press(NSDictionary *request) {
    auto menu = popup();
    if (NSNumber *item = request[@"item"]) {
        if (!menu) return @{@"error": @"the plugin menu has closed"};
        std::vector<QObject *> told;
        std::vector<QAction *> all;
        entries(menu, told, all);
        if (item.unsignedLongValue >= all.size()) return @{@"error": @"the menu has changed"};
        picked = all[item.unsignedLongValue];
        pickedCount = countOf(picked);
        closeWidget(menu);
    } else {
        leaveMenus();
        if (NSString *name = request[@"button"]) {
            auto a = enabledAction(name.UTF8String);
#ifdef RENIUM_LAZY_VIEW
            // Studio can leave these enabled while writing a script's server copy.
            // Only reserve a start when we can actually press the button.
            if (startsTest(name) && testTaken(a != nullptr)) return @{@"error": @"a test session is already running"};
#endif
            if (!a && !strcmp(name.UTF8String, soloSwitch)) return @{@"waiting": @YES};
            if (!a) return @{@"error": @"the plugin button is unavailable"};
#ifdef RENIUM_LAZY_VIEW
            extern void markChanged();
            if (request[@"changed"]) markChanged();
            activateWithRecovery(a, QAction::Trigger);
#else
            a->activate(QAction::Trigger);
#endif
        }
    }
    return @{};
}

// A file answer belongs to one request and one dialog, across all test
// processes. The launcher stages the input files and delivers any output. When
// a plugin may go on working with them, it passes the right to the files
// themselves.
extern "C" int64_t sandbox_extension_consume(const char *token);
__attribute__((constructor)) static void openFiles() {
    @autoreleasepool {
        auto file = [@(getenv("RENIUM_EDIT_HOME") ?: "") stringByAppendingPathComponent:@"access"];
        auto tokens = [NSString stringWithContentsOfFile:file encoding:NSUTF8StringEncoding error:nil];
        for (NSString *token in [tokens componentsSeparatedByString:@"\n"])
            if (token.length) sandbox_extension_consume(token.UTF8String);
    }
}
static Array selection(bool saving, bool multiple = false) {
    auto root = @(getenv("RENIUM_EDIT_HOME"));
    auto pending = [root stringByAppendingPathComponent:@"files.json"];
    auto used = [root stringByAppendingPathComponent:@"selected.json"];
    // The driver can remove the receipt as soon as the rename succeeds.
    auto data = [NSData dataWithContentsOfFile:pending];
    if (!data || rename(pending.fileSystemRepresentation, used.fileSystemRepresentation)) {
        [[NSData data] writeToFile:[root stringByAppendingPathComponent:@"cancelled"] atomically:NO];
        return utf8("", 0);
    }
    NSDictionary *paths = [NSJSONSerialization JSONObjectWithData:data options:0 error:nil];
    NSArray *files = paths[@"open"];
    for (NSString *token in paths[@"tokens"]) sandbox_extension_consume(token.UTF8String);
    NSString *path = saving ? paths[@"save"] : multiple ? [files componentsJoinedByString:@"\n"] : files.firstObject;
    return utf8(path.UTF8String, (int)[path lengthOfBytesUsingEncoding:NSUTF8StringEncoding]);
}

extern Array askOne(void *, const Array &, const Array &, const Array &, Array *, int)
    __asm__("__ZN11QFileDialog15getOpenFileNameEP7QWidgetRK7QStringS4_S4_PS2_6QFlagsINS_6OptionEE");
extern Widgets askMany(void *, const Array &, const Array &, const Array &, Array *, int)
    __asm__("__ZN11QFileDialog16getOpenFileNamesEP7QWidgetRK7QStringS4_S4_PS2_6QFlagsINS_6OptionEE");
extern Array askFolder(void *, const Array &, const Array &, int)
    __asm__("__ZN11QFileDialog20getExistingDirectoryEP7QWidgetRK7QStringS4_6QFlagsINS_6OptionEE");
extern Widgets split(const Array &, unsigned short, int, int)
    __asm__("__ZNK7QString5splitE5QCharNS_13SplitBehaviorEN2Qt15CaseSensitivityE");
static Array one(void *, const Array &, const Array &, const Array &, Array *, int) {
    return selection(false);
}
static Array folder(void *, const Array &, const Array &, int) { return selection(false); }
static Widgets many(void *, const Array &, const Array &, const Array &, Array *, int) {
    return split(selection(false, true), '\n', 1, 1);
}

// The importer for 3D models and a plugin's request for files make a dialog of
// their own and read from it what was chosen.
struct QFileDialog : QObject { int acceptMode() const; };
extern void tellChosen(QObject *, const Array &) __asm__("__ZN11QFileDialog12fileSelectedERK7QString");
extern Widgets chosenFiles(QObject *) __asm__("__ZNK11QFileDialog13selectedFilesEv");
extern void finishDialog(QObject *, int) __asm__("__ZN7QDialog4doneEi");
static QObject *chooser;
static std::string choice;
static void chooseFiles(QFileDialog *dialog) {
    auto files = selection(dialog->acceptMode() == 1, true);
    chooser = dialog;
    choice = string(files).UTF8String;
    auto first = choice.substr(0, choice.find('\n'));
    if (!choice.empty()) tellChosen(dialog, utf8(first.data(), (int)first.size()));
    finishDialog(dialog, !choice.empty());
}
static Widgets chosen(QObject *dialog) {
    if (dialog != chooser) return chosenFiles(dialog);
    return split(utf8(choice.data(), (int)choice.size()), '\n', 1, 1);
}
__attribute__((used, section("__DATA,__interpose")))
static const struct { decltype(&chosenFiles) use, orig; } readChosen = { chosen, chosenFiles };
__attribute__((used, section("__DATA,__interpose")))
static const struct { decltype(&askOne) use, orig; } openOne = { one, askOne };
__attribute__((used, section("__DATA,__interpose")))
static const struct { decltype(&askFolder) use, orig; } openFolder = { folder, askFolder };
__attribute__((used, section("__DATA,__interpose")))
static const struct { decltype(&askMany) use, orig; } openMany = { many, askMany };

// The folder of the user's plugins from the store is a link in this home. Studio
// follows it, doesn't know the place it finds and fetches each plugin again.
extern Array realFolder(const void *) __asm__("__ZNK9QFileInfo13canonicalPathEv");
extern Array givenFolder(const void *) __asm__("__ZNK9QFileInfo12absolutePathEv");
static bool inStore(const Array &path) {
    static const char16_t store[] = u"/InstalledPlugins/";
    return memmem(path.bytes(), path.d->size * sizeof *store, store, sizeof store - sizeof *store);
}
static Array pluginFolder(const void *file) {
    return inStore(givenFolder(file)) ? givenFolder(file) : realFolder(file);
}
__attribute__((used, section("__DATA,__interpose")))
static const struct { decltype(&realFolder) use, orig; } storePlugins = { pluginFolder, realFolder };

// Supply the answer only while Studio is asking where to save this place.
// The host moves the finished file out of the sandbox.
extern Array ask(void *, const Array &, const Array &, const Array &, Array *, int)
    __asm__("__ZN11QFileDialog15getSaveFileNameEP7QWidgetRK7QStringS4_S4_PS2_6QFlagsINS_6OptionEE");
static thread_local const char *destination;
static Array choose(void *, const Array &, const Array &, const Array &, Array *, int) {
    if (!destination) return selection(true);
    auto path = destination;
    destination = nullptr;
    return utf8(path, (int)strlen(path));
}
__attribute__((used, section("__DATA,__interpose")))
static const struct { decltype(&ask) use, orig; } saveAs = { choose, ask };

extern QObject *focusViewport(NSString *);
struct Pixel { int x, y; };
struct PointF { double x, y; };
extern Pixel globalPoint(QObject *, const Pixel &) __asm__("__ZNK7QWidget11mapToGlobalERK6QPoint");
extern void mouseEvent(QEvent *, int, const PointF &, const PointF &, int, int, int)
    __asm__("__ZN11QMouseEventC1EN6QEvent4TypeERK7QPointFS4_N2Qt11MouseButtonE6QFlagsIS6_ES7_INS5_16KeyboardModifierEE");
extern void keyWithCode(QEvent *, int, int, int, unsigned, unsigned, unsigned, const Array &, bool, unsigned short)
    __asm__("__ZN9QKeyEventC1EN6QEvent4TypeEi6QFlagsIN2Qt16KeyboardModifierEEjjjRK7QStringbt");

// Studio reads nativeVirtualKey, the Mac hardware code, even for Qt events.
static unsigned virtualKey(NSString *name) {
    static NSArray *keys = [[@"A S D F H G Z X C V - B Q W E R Y T One Two Three Four Six Five Equals Nine Seven Minus "
        @"Eight Zero RightBracket O U LeftBracket I P Return L J Quote K Semicolon BackSlash Comma Slash N M Period "
        @"Tab Space Backquote Backspace - Escape RightMeta LeftMeta LeftShift CapsLock LeftAlt LeftControl RightShift "
        @"RightAlt RightControl - F17 KeypadPeriod - KeypadMultiply - KeypadPlus - Clear - - - KeypadDivide KeypadEnter "
        @"- KeypadMinus F18 F19 KeypadEquals KeypadZero KeypadOne KeypadTwo KeypadThree KeypadFour KeypadFive KeypadSix "
        @"KeypadSeven F20 KeypadEight KeypadNine - - - F5 F6 F7 F3 F8 F9 - F11 - F13 F16 F14 - F10 Menu F12 - F15 Help "
        @"Home PageUp Delete F4 End F2 PageDown F1 Left Right Down Up" componentsSeparatedByString:@" "] retain];
    return (unsigned)[keys indexOfObject:name];
}

// A script's mouse goes to one window. Without a desktop nobody tells the last
// one that the pointer or the keyboard has left it.
extern QObject *viewportOf(NSString *), *focusWidget() __asm__("__ZN12QApplication11focusWidgetEv");
extern uintptr_t widgetId(const QObject *) __asm__("__ZNK7QWidget5winIdEv");
extern QObject *findWidget(uintptr_t) __asm__("__ZN7QWidget4findEy");
extern bool deliver(QObject *, QEvent *) __asm__("__ZN16QCoreApplication15notifyInternal2EP7QObjectP6QEvent");

// What the window did with a drop, or 0 if it didn't want the event.
template<typename Make> static int tell(QObject *window, Make make) {
    alignas(16) int event[32] = {};
    make((QEvent *)event);
    deliver(window, (QEvent *)event);
    int action = ((char *)event)[18] & 4 ? event[13] : 0;
    (**(void (***)(void *))event)(event); // its destructor
    return action;
}

static NSDictionary *enterPanel(NSString *panel, bool click) {
    static uintptr_t over;
    auto next = viewportOf(panel), last = over ? findWidget(over) : viewportOf(nil);
    if (!next) return @{};
    bool changed = last != next || (click && focusWidget() != next);
    over = widgetId(next);
    if (last && last != next) tell(last, [](QEvent *e) { plainEvent(e, 11); }); // Leave
    if (click) focusViewport(panel);
    return @{@"changed": @(changed)};
}

// A plugin's drag from one panel to another. Qt would follow the mouse of the
// Mac, so this one waits for the driver's.
struct QMimeData;
struct QDrag : QObject {
    QMimeData *mimeData() const;
    QObject *source() const;
};
extern int followMouse(QDrag *, int) __asm__("__ZN5QDrag4execE6QFlagsIN2Qt10DropActionEE");
extern QObject *dropSource(const QEvent *) __asm__("__ZNK10QDropEvent6sourceEv");
extern void dragEnter(QEvent *, const Pixel &, int, const QMimeData *, int, int)
    __asm__("__ZN15QDragEnterEventC1ERK6QPoint6QFlagsIN2Qt10DropActionEEPK9QMimeDataS3_INS4_11MouseButtonEES3_INS4_16KeyboardModifierEE");
extern void dragMove(QEvent *, const Pixel &, int, const QMimeData *, int, int, int)
    __asm__("__ZN14QDragMoveEventC1ERK6QPoint6QFlagsIN2Qt10DropActionEEPK9QMimeDataS3_INS4_11MouseButtonEES3_INS4_16KeyboardModifierEEN6QEvent4TypeE");
extern void dragLeave(QEvent *) __asm__("__ZN15QDragLeaveEventC1Ev");
extern void drop(QEvent *, const PointF &, int, const QMimeData *, int, int, int)
    __asm__("__ZN10QDropEventC1ERK7QPointF6QFlagsIN2Qt10DropActionEEPK9QMimeDataS3_INS4_11MouseButtonEES3_INS4_16KeyboardModifierEEN6QEvent4TypeE");
extern void makeLoop(void *, QObject *) __asm__("__ZN10QEventLoopC1EP7QObject");
extern int runLoop(void *, int) __asm__("__ZN10QEventLoop4execE6QFlagsINS_17ProcessEventsFlagEE");
extern void leaveLoop(void *, int) __asm__("__ZN10QEventLoop4exitEi");
extern void endLoop(void *) __asm__("__ZN10QEventLoopD1Ev");

static NSUInteger pressed; // the left button over a panel
static struct {
    QDrag *drag;
    void *loop;
    int actions, action;
    uintptr_t over;
} dragged;

static NSUInteger pressedButtons(id, SEL) { return pressed; }
__attribute__((constructor)) static void ownButtons() {
    method_setImplementation(class_getClassMethod(NSEvent.class, @selector(pressedMouseButtons)), (IMP)pressedButtons);
}
static int followInput(QDrag *drag, int actions) {
    if (!pressed || dragged.drag) return 0;
    alignas(16) char loop[64];
    makeLoop(loop, nullptr);
    dragged = {drag, loop, actions};
    runLoop(loop, 0);
    endLoop(loop);
    return std::exchange(dragged, {}).action;
}
// Tells a plugin's drag from one of an asset. Qt only knows its own.
static QObject *sourceOf(const QEvent *event) { return dragged.drag ? dragged.drag->source() : dropSource(event); }
__attribute__((used, section("__DATA,__interpose")))
static const struct { decltype(&followMouse) use, orig; } drags = { followInput, followMouse };
__attribute__((used, section("__DATA,__interpose")))
static const struct { decltype(&dropSource) use, orig; } sources = { sourceOf, dropSource };

static NSDictionary *drag(NSString *panel, PointF at, int state) {
    pressed = state != 2;
    if (!dragged.drag) return @{};
    auto next = viewportOf(panel), last = dragged.over ? findWidget(dragged.over) : nullptr;
    auto data = dragged.drag->mimeData();
    int actions = dragged.actions;
    Pixel p{(int)at.x, (int)at.y};
    if (last && last != next) tell(last, dragLeave);
    if (next && last != next) tell(next, [&](QEvent *e) { dragEnter(e, p, actions, data, 1, 0); });
    dragged.over = next ? widgetId(next) : 0;
    if (state != 2) {
        if (next) tell(next, [&](QEvent *e) { dragMove(e, p, actions, data, 1, 0, 61); });
    } else {
        if (next) dragged.action = tell(next, [&](QEvent *e) { drop(e, at, actions, data, 0, 0, 63); });
        leaveLoop(dragged.loop, 0);
    }
    return @{@"dragging": @YES};
}

static NSDictionary *viewportInput(NSDictionary *r) {
    if (r[@"enter"]) return enterPanel(r[@"panel"], [r[@"click"] boolValue]);
    if (r[@"drag"]) return drag(r[@"panel"], {[r[@"x"] doubleValue], [r[@"y"] doubleValue]}, [r[@"drag"] intValue]);
    auto target = focusViewport(nil);
    if (!target) return @{@"error": @"Studio has no Edit viewport"};
    if (r[@"focus"]) return @{};
    bool down = [r[@"down"] boolValue];
    if (r[@"text"] || r[@"key"]) {
        NSString *text = r[@"text"] ?: @"";
        unsigned code = r[@"key"] ? virtualKey(r[@"key"]) : 0xffff;
        if (code > 0xffff) return @{@"error": @"No Mac key for this input"};
        auto value = utf8(text.UTF8String, (int)strlen(text.UTF8String));
        for (int type = 6; type <= 7; type++) {
            if (r[@"key"] && down != (type == 6)) continue;
            auto event = (QEvent *)::operator new(160);
            keyWithCode(event, type, 0, 0, 0, code, 0, value, false, 1);
            QCoreApplication::postEvent(target, event, 0);
        }
        return @{};
    }
    int b = [r[@"mouse"] intValue];
    int held = [r[@"held"] intValue];
    held = down ? held | b : held & ~b;
    auto event = (QEvent *)::operator new(160);
    PointF point{[r[@"x"] doubleValue], [r[@"y"] doubleValue]};
    auto global = globalPoint(target, {(int)point.x, (int)point.y});
    mouseEvent(event, !b ? 5 : down ? 2 : 3, point, {(double)global.x, (double)global.y}, b, held, 0);
    QCoreApplication::postEvent(target, event, 0);
    return @{};
}

// A mutable snapshot is local to this process. No system input is sent.
static NSDictionary *gamepad(NSDictionary *r) {
    static GCController *controller;
    auto center = NSNotificationCenter.defaultCenter;
    bool disconnect = [r[@"gamepad"] isEqual:@NO];
    if (controller && (disconnect || [r[@"gamepad"] isEqual:@""])) {
        [center postNotificationName:GCControllerDidDisconnectNotification object:controller];
        [controller release];
        controller = nil;
    }
    if (disconnect) return @{};
    if (!focusViewport(r[@"panel"])) return @{@"error": @"Studio has no unique viewport for gamepad input"};
    if (!controller) {
        controller = [[GCController controllerWithExtendedGamepad] retain];
        [center postNotificationName:GCControllerDidConnectNotification object:controller];
    }
    auto g = controller.extendedGamepad;
    NSString *key = r[@"gamepad"];
    if (!key.length) return @{};
    float x = [r[@"x"] floatValue], y = [r[@"y"] floatValue];
    if ([key hasPrefix:@"Thumbstick"]) {
        auto stick = [key isEqual:@"Thumbstick1"] ? g.leftThumbstick : g.rightThumbstick;
        [stick setValueForXAxis:x yAxis:y];
    } else if ([key hasPrefix:@"DPad"]) {
        if ([key isEqual:@"DPadLeft"] || [key isEqual:@"DPadRight"])
            [g.dpad setValueForXAxis:[key isEqual:@"DPadLeft"] ? -x : x yAxis:g.dpad.yAxis.value];
        else
            [g.dpad setValueForXAxis:g.dpad.xAxis.value yAxis:[key isEqual:@"DPadDown"] ? -x : x];
    } else {
        GCControllerButtonInput *button = nil;
        if ([key isEqual:@"ButtonA"]) button = g.buttonA;
        if ([key isEqual:@"ButtonB"]) button = g.buttonB;
        if ([key isEqual:@"ButtonX"]) button = g.buttonX;
        if ([key isEqual:@"ButtonY"]) button = g.buttonY;
        if ([key isEqual:@"ButtonStart"]) button = g.buttonMenu;
        if ([key isEqual:@"ButtonSelect"]) button = g.buttonOptions;
        if ([key isEqual:@"ButtonL1"]) button = g.leftShoulder;
        if ([key isEqual:@"ButtonR1"]) button = g.rightShoulder;
        if ([key isEqual:@"ButtonL2"]) button = g.leftTrigger;
        if ([key isEqual:@"ButtonR2"]) button = g.rightTrigger;
        if ([key isEqual:@"ButtonL3"]) button = g.leftThumbstickButton;
        if ([key isEqual:@"ButtonR3"]) button = g.rightThumbstickButton;
        if (!button) return @{@"error": [@"unavailable gamepad button: " stringByAppendingString:key]};
        [button setValue:x];
    }
    return @{};
}

// Studio's own switch for Team Create asks Roblox and then opens the place again.
struct Argument { const void *data; const char *type; };
extern bool invoke(QObject *, const char *, int, Argument, Argument, Argument, Argument, Argument, Argument, Argument,
                   Argument, Argument, Argument, Argument)
    __asm__("__ZN11QMetaObject12invokeMethodEP7QObjectPKcN2Qt14ConnectionTypeE22QGenericReturnArgument"
            "16QGenericArgumentS7_S7_S7_S7_S7_S7_S7_S7_S7_");
static NSDictionary *teamCreate(bool on) {
    auto widgets = QApplication::allWidgets();
    for (int i = widgets.d->begin; i < widgets.d->end; i++) {
        auto w = widgets.d->items[i];
        if (strcmp(w->metaObject()->className(), "RobloxTeamCreateWidget")) continue;
        bool sure = true; // no question before it is switched off
        auto slot = on ? "onTurnOnButtonClicked" : "turnOffTeamCreateMainThread";
        Argument given = on ? Argument{} : Argument{&sure, "bool"};
        if (invoke(w, slot, 2, {}, given, {}, {}, {}, {}, {}, {}, {}, {}, {})) return @{}; // queued
    }
    return @{@"error": @"Studio has no switch for Team Create"};
}

extern NSDictionary *screen(NSDictionary *);
static NSDictionary *execute(NSDictionary *request) {
    if (request[@"complete"]) {
        auto widgets = QApplication::allWidgets();
        for (int i = widgets.d->begin; i < widgets.d->end; i++) {
            auto w = widgets.d->items[i];
            if (!w->qt_metacast("RBX::ScriptEditor::ScriptEditor") || !shown(w, nullptr) ||
                ![string(w->objectName()) isEqualToString:@"ScriptTextEditor"]) continue;
            sendKey(w, '.', 0x04000000, utf8(".", 1)); // Invoke Completions
            return @{};
        }
        return @{@"error": @"Studio has no active script editor"};
    }
    if (request[@"wake"]) {
#ifdef RENIUM_LAZY_VIEW
        extern bool prepareTestCopy(const char *, bool);
        id folder = request[@"testCopy"];
        bool solo = [request[@"solo"] boolValue];
        if (!prepareTestCopy([folder isKindOfClass:NSString.class] ? [folder fileSystemRepresentation] : "", solo))
            return @{};
        return solo ? @{@"soloTestCopy": @YES} : @{@"testCopy": @YES};
#else
        return @{};
#endif
    }
    if (request[@"watch"] || request[@"save"]) {
#ifdef RENIUM_LAZY_VIEW
        extern bool watchEdit(bool save, bool publish, bool joined);
        bool watches = watchEdit(request[@"save"], request[@"publish"], [request[@"joined"] boolValue]);
#else
        bool watches = false;
#endif
        if (request[@"watch"]) return @{@"watches": @(watches)};
    }
    if (request[@"camera"]) {
#ifdef RENIUM_LAZY_VIEW
        extern bool enableRenderer(bool);
        if (!enableRenderer(false)) return @{@"error": @"Studio could not start the Edit camera"};
#endif
        return @{};
    }
    if (request[@"viewport"]) return viewportInput(request);
    if (request[@"gamepad"]) return gamepad(request);
    if (NSString *source = request[@"bar"]) return commandBar(source, [request[@"switch"] boolValue]);
    if (request[@"commands"]) return commands();
    if (request[@"press"]) return press(request);
    if (request[@"team"]) return teamCreate([request[@"team"] boolValue]);
    if (request[@"capture"] || request[@"finish"] || request[@"closed"] || request[@"resize"]) return screen(request);
#ifdef RENIUM_LAZY_VIEW
    extern bool renderersGone();
    if (request[@"testing"]) return @{@"testing": @(testTaken())};
    if (request[@"endTest"]) {
        bool waiting = testRemains();
        if (waiting) stopPlaying();
        return @{@"waiting": @(waiting)};
    }
    if (request[@"recover"]) {
        // What this prepares is for the caller's own test, and Studio won't take that beside another one.
        if (testTaken()) return @{@"testing": @YES};
        recoverBeforePlay([request[@"clients"] intValue]);
        return @{};
    }
    if (request[@"release"]) return @{@"waiting": @(!renderersGone())};
#endif
    if (NSString *file = request[@"save"]) {
        auto a = action("fileSaveAsAction");
        // With Team Create, Studio hides this and offers a copy of what Roblox has. The place here goes
        // into a file like any other. Qt never enables what is hidden.
        auto copy = action("downloadPlaceCopyAction");
        bool hidden = a && !a->isVisible() && copy && copy->isEnabled();
        if (hidden) a->setVisible(true), a->setEnabled(true);
        if (!a || !a->isEnabled()) return @{@"error": @"Save As is unavailable in Studio"};
        // Qt also uses this string for the place name. Keep its Unicode spelling.
        destination = [NSHomeDirectory() stringByAppendingPathComponent:file].UTF8String;
        a->activate(QAction::Trigger);
        if (hidden) a->setEnabled(false), a->setVisible(false);
        if (destination) {
            destination = nullptr;
            return @{@"error": @"Studio did not ask for a place file"};
        }
        return @{};
    }
    return @{@"error": @"unknown editor request"};
}

// rbx aligns frames and audio by their modification times, independent of
// how long PNG compression or finalizing a WAV takes.
bool timestamp(NSString *path, uint64_t ns) {
    timespec times[] = {{0, UTIME_OMIT}, {(time_t)(ns / NSEC_PER_SEC), (long)(ns % NSEC_PER_SEC)}};
    return !utimensat(AT_FDCWD, path.fileSystemRepresentation, times, 0);
}

bool emitFile(NSData *bytes, NSString *file, uint64_t drawn) {
    auto out = [NSHomeDirectory() stringByAppendingPathComponent:file];
    auto part = [out stringByAppendingString:@".part"];
    return [bytes writeToFile:part atomically:NO] && (!drawn || timestamp(part, drawn)) &&
        !rename(part.fileSystemRepresentation, out.fileSystemRepresentation);
}

void replyTo(NSNumber *number, NSDictionary *result) {
    NSString *file = [NSString stringWithFormat:@"reply-%@.json", number];
    NSData *reply = [NSJSONSerialization dataWithJSONObject:result options:0 error:nil];
    emitFile(reply, file, 0);
}

extern "C" void reniumCommand(NSString *recovery) {
    @autoreleasepool {
        if (recovery) {
            bool free = true;
#ifdef RENIUM_LAZY_VIEW
            extern bool awaitCopy();
            free = awaitCopy();
#endif
            extern void saveAgain();
            if (!free || execute(@{@"save": recovery})[@"error"]) saveAgain();
            return;
        }
        // A delayed wake for an expired command must not execute its replacement twice.
        auto path = [NSHomeDirectory() stringByAppendingPathComponent:@"request.json"];
        auto taken = [NSHomeDirectory() stringByAppendingPathComponent:@"taken.json"];
        if (rename(path.fileSystemRepresentation, taken.fileSystemRepresentation)) return;
        NSData *bytes = [NSData dataWithContentsOfFile:taken];
        unlink(taken.fileSystemRepresentation);
        if (!bytes) return;
        NSDictionary *request = [NSJSONSerialization JSONObjectWithData:bytes options:0 error:nil];
        NSDictionary *result = execute(request);
        if (result) replyTo(request[@"id"], result);
    }
}
