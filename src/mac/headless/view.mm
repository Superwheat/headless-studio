// Studio arm64. layout.py checks this adapter's references and supplies their shifts.
// Keep Studio's render jobs, but give them a view with no graphics device
// until a frame is requested. The clock, camera and GUI still run normally.
#include "hold.h"
#include "qt.h"
#include <CommonCrypto/CommonDigest.h>
#include <ImageIO/ImageIO.h>
#include <algorithm>
#include <array>
#include <atomic>
#include <climits>
#include <cmath>
#include <condition_variable>
#include <crt_externs.h>
#include <curl/curl.h>
#include <dirent.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <fstream>
#include <functional>
#include <istream>
#include <iterator>
#include <libproc.h>
#include <list>
#include <mach-o/dyld.h>
#include <mach-o/getsect.h>
#include <mach/mach.h>
#include <mach/mach_vm.h>
#include <map>
#include <memory>
#include <mutex>
#include <os/lock.h>
#include <pthread.h>
#include <set>
#include <spawn.h>
#include <sstream>
#include <stdexcept>
#include <string>
#include <string_view>
#include <sys/mman.h>
#include <sys/proc.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/event.h>
#include <sys/time.h>
#include <sys/wait.h>
#include <unistd.h>
#include <unordered_map>
#include <utility>
#include <vector>
#include <zlib.h>

#ifdef RENIUM_LAZY_VIEW
static void noteLinked(char *request, const std::string &url);
static void keepAnswers(char *request, const std::string &url);
#endif
namespace {
// All addresses are those of Studio 0.751.0.7511598. layout.py finds each in the Studio at hand and
// passes on what differs there. A row of places that moved alike is one entry.
struct Move { uintptr_t first, last; int by; };
constexpr int NOWHERE = -1; // this Studio lacks it
#ifdef RENIUM_PACKAGED
#include "prepared.h"
#else
constexpr Move moves[] = {RENIUM_LAYOUT};
#endif
struct StudioImage {
    uintptr_t start;
    uintptr_t operator+(uintptr_t site) const {
        size_t low = 0, high = std::end(moves) - std::begin(moves) - 1;
        while (low < high) {
            auto half = (low + high) / 2;
            if (moves[half].last < site) low = half + 1;
            else high = half;
        }
        return moves[low].by == NOWHERE ? 0 : start + site + moves[low].by;
    }
};
#ifndef RENIUM_PACKAGED
// An offset in Studio's objects, as Studio's own instruction at this address has it.
constexpr int at(uintptr_t place, int was) {
    constexpr struct { uintptr_t place; int now; } moved[] = {RENIUM_FIELDS};
    for (auto m : moved) if (m.place == place) return m.now;
    return was;
}
// Whether something this function needs is missing. layout.py looks for these questions: whoever
// calls the function can go on without it. What Studio itself would call stays with Studio instead.
constexpr bool lacks(const char *function) {
    constexpr const char *missing[] = {RENIUM_LACKS};
    for (auto name : missing) {
        size_t i = 0;
        while (name[i] && name[i] == function[i]) ++i;
        if (!name[i] && !function[i]) return true;
    }
    return false;
}
#endif
const StudioImage base{[]() -> uintptr_t {
    for (uint32_t i = 0; i < _dyld_image_count(); i++) {
        auto header = _dyld_get_image_header(i);
        if (header->filetype == MH_EXECUTE) return (uintptr_t)header;
    }
    return 0;
}()};

// The end of a server test tells every Studio with the same temporary folder to end its
// own, so every session of this engine. Under a name of its own, nobody else listens.
[[maybe_unused]] const bool named = [] {
    auto home = getenv("RENIUM_EDIT_HOME");
    if (lacks("named") || !home || strcmp(getprogname(), "ReniumEngine")) return false;
    char own[18];
    snprintf(own, sizeof own, "EndTestOf%08x", (unsigned)std::hash<std::string>()(home));
    auto name = (vm_address_t)(base + 0xbdcba30);
    auto task = mach_task_self();
    if (vm_protect(task, name, 17, false, VM_PROT_READ | VM_PROT_WRITE | VM_PROT_COPY)) return false;
    memcpy((void *)name, own, 17);
    return !vm_protect(task, name, 17, false, VM_PROT_READ);
}();

// These run before any view exists, even when Studio has to use its own renderer.
bool replaceAt(uintptr_t slot, uintptr_t original, uintptr_t replacement) {
    auto task = mach_task_self();
    if (slot && original && *(uintptr_t *)slot == original &&
        vm_protect(task, slot, sizeof(void *), false, VM_PROT_READ | VM_PROT_WRITE | VM_PROT_COPY) == KERN_SUCCESS) {
        *(uintptr_t *)slot = replacement;
        vm_protect(task, slot, sizeof(void *), false, VM_PROT_READ);
        return true;
    }
    return false;
}
bool replaceMethod(uintptr_t offset, uintptr_t original, uintptr_t replacement) {
    return replaceAt(base + offset, base + original, replacement);
}

// Studio already asks for HTTP/2 on reads. Let its API posts use the same
// connection, even while curl is still negotiating it for the first request.
// The server can still select HTTP/1.1.
static void shareApiConnection(char *request) {
    auto set = (decltype(&curl_easy_setopt))(base + 0x3527b60);
    if (!set || lacks("shareApiConnection")) return;
    auto &version = *(int *)(request + at(0x33f2f78, 0x2e4));
    auto curl = *(CURL **)(request + at(0x33f3e78, 0x460));
    if (version == 11 && curl && !set(curl, CURLOPT_HTTP_VERSION, (long)CURL_HTTP_VERSION_2TLS) &&
        !set(curl, CURLOPT_PIPEWAIT, 1L)) version = 20;
}

// Our driver's address is plain HTTP on this Mac, with the sign-in in the request. Where the
// environment names a proxy for that, only addRequest can send it past the proxy.
static bool reachesDriver() {
    if (!getenv("http_proxy") && !getenv("all_proxy") && !getenv("ALL_PROXY")) return true;
#ifdef RENIUM_LAZY_VIEW
    return !lacks("addRequest");
#else
    return false;
#endif
}

// A player has no character until the avatar's address answers or fails, and
// then gets the plain one. Where the connection is lost, Studio would wait for
// a minute. The time allowed belongs to this request alone. See net.rs.
void *startRequest(char *request, void *how, const std::string &url) {
    // Our driver renews the sign-in, so that the end of a Studio can't lose it. See mac_renewals.rs.
    static const char *renewals = reachesDriver() ? getenv("RENIUM_RENEWALS") : nullptr;
    if (renewals && url == "https://apis.roblox.com/oauth/v1/token") return startRequest(request, how, renewals);
    // It also knows where to sign in. Without an answer from it the next attempt goes to Roblox.
    static std::atomic<bool> asked;
    if (renewals && url == "https://apis.roblox.com/oauth/.well-known/openid-configuration" && !asked.exchange(true))
        return startRequest(request, how, std::string(renewals) + "/where");
    // After any renewal that failed Studio has Roblox cancel the saved sign-in, also when Roblox was only busy.
    static const bool signsIn = getenv("RENIUM_SIGN_IN");
    if (!signsIn && url == "https://apis.roblox.com/oauth/v1/token/revoke") return startRequest(request, how, "http://127.0.0.1:9/");
    auto &limit = *(long *)(request + at(0x33f2e44, 0x1b0)); // to connect, in milliseconds
    if (limit > 5000 && url.find("/avatar/avatar-fetch/") != std::string::npos) limit = 5000;
    auto path = std::string_view(url).substr(0, url.find('?'));
    // Only --sign-in has somebody to use a code. Even an invisible login page asks for one.
    if (!signsIn && path == "https://apis.roblox.com/auth-token-service/v1/login/create")
        return startRequest(request, how, "blocked://isolated");
    if (path == "https://apis.roblox.com/studio-user-data-api/plugin-metadata" && getenv("RENIUM_NO_PLUGINS")) return startRequest(request, how, "blocked://isolated");
    // Studio gives some answers three seconds, such as whether the user may open the place, and does not
    // open it without one. That a connection went silent is known after ten. The lists it starts with
    // have as long, even when several players start together.
    auto &answer = *(long *)(request + at(0x33f2e78, 0x1b8));
    if (answer > 0 && answer < 20000 && hold::isService(hold::hostOf(url.c_str()))) answer = 20000;
    bool api = !signsIn && path.find("https://apis.roblox.com/") == 0;
    auto result = ((void *(*)(char *, void *, const std::string &))(base + 0x33f2b88))(request, how, url);
    if (api) shareApiConnection(request);
    // Studio trusts only the certificates that come with it. This is what SSL_CERT_FILE names.
    static const char *trusted = getenv("RENIUM_CERTIFICATES");
    auto curl = *(CURL **)(request + at(0x33f3e78, 0x460));
    if (trusted && curl) ((decltype(&curl_easy_setopt))(base + 0x3527b60))(curl, CURLOPT_CAINFO, trusted);
#ifdef RENIUM_LAZY_VIEW
    noteLinked(request, url);
    keepAnswers(request, url);
#endif
    return result;
}

// Before Studio signs in. A constructor function would run before `base` is known.
[[maybe_unused]] const bool renewalsMoved = [] {
    if (strcmp(getprogname(), "ReniumEngine")) return false;
    replaceMethod(0xcad8560, 0x33f2b88, (uintptr_t)startRequest);
    return replaceMethod(0xcad89e0, 0x33f2b88, (uintptr_t)startRequest);
}();
}

#ifdef RENIUM_LAZY_VIEW
extern void retainRenderer(unsigned);
extern void endTestRendering();
extern void tellStands(NSDictionary *at);
static void watchTrails();
static void allowTouch(double);
static void printError(const std::string &);
static hold::Time filesWait();
static uint64_t filesApart(uint64_t);
static bool filesLost();
extern bool rendererIdle();
extern void releaseRenderer();
extern bool preparingCapture(bool screenshot);
extern bool fixedViewport(bool server, unsigned &w, unsigned &h);
extern bool loadingCapture();
extern bool stillCapture();
extern std::atomic<bool> fullRate;
extern "C" void dropLayers(void);
extern std::atomic<unsigned> scenes[2], picturesAsked;

static void savesChanges(void *model, bool publish = false);

// The driver, outside Studio's sandbox, exchanges this test's file with rbx.
namespace {
static void readTestScripts(bool prepare = false);
static std::mutex testCopyLock;
static std::string testCopy;
static bool forSolo, canChangeSolo;
static std::string takeTestCopy(bool solo) {
    std::lock_guard<std::mutex> hold(testCopyLock);
    return solo == forSolo ? std::exchange(testCopy, {}) : std::string{};
}
}
bool prepareTestCopy(const char *folder, bool solo) {
    if (solo && !canChangeSolo) return false;
    if (!*folder) readTestScripts(true);
    std::lock_guard<std::mutex> hold(testCopyLock);
    testCopy = folder;
    forSolo = solo;
    return true;
}

namespace {
// Whether that frame, a function's __builtin_frame_address(0), is a caller's. Each frame knows the one
// that called it, and the first of a thread or of one of Studio's tasks has a zero there (2f27454).
// Not told by the thread: where a task of Studio's waits for a lock, it can go on on another.
static bool calledFrom(uintptr_t frame) {
    auto here = (uintptr_t)__builtin_frame_address(0);
    while (here < frame) {
        auto caller = *(const uintptr_t *)here;
        if (caller <= here) return false;
        here = caller;
    }
    return here == frame;
}
// The same for one that is asked for often: down to `lowest`, its stack is known.
static bool onStack(uintptr_t frame, uintptr_t &lowest) {
    auto here = (uintptr_t)__builtin_frame_address(0);
    if (here > frame || (here < lowest && !calledFrom(frame))) return false;
    lowest = std::min(lowest, here);
    return true;
}

// A lock of Studio's own kind, for what stays locked while Studio's code runs: where that waits,
// the task goes on on another thread, which must not unlock a std::mutex.
struct StudioLock {
    uintptr_t &lock; // 1 while it is free
    explicit StudioLock(uintptr_t &of) : lock(of) { ((void (*)(uintptr_t *))(base + 0x2f24b14))(&lock); }
    ~StudioLock() { ((void (*)(uintptr_t *))(base + 0x2f24be8))(&lock); }
    StudioLock(const StudioLock &) = delete;
};

// The server file and a recovery copy can both hold up Play. Use fast
// compression only on their save workers. Leave ordinary saves unchanged.
static std::atomic<int> requestedPlayers;
static void startServer(int count);
static void cancelServer();

// A worker can change threads inside a call. Its stack stays with it.
struct Calls {
    std::mutex guard;
    std::vector<uintptr_t> frames;
    bool here() {
        std::lock_guard<std::mutex> hold(guard);
        return std::any_of(frames.begin(), frames.end(), calledFrom);
    }
};
struct ActiveCall {
    Calls &calls;
    uintptr_t frame;
    ActiveCall(Calls &calls, uintptr_t frame) : calls(calls), frame(frame) {
        if (!frame) return;
        std::lock_guard<std::mutex> hold(calls.guard);
        calls.frames.push_back(frame);
    }
    ~ActiveCall() {
        if (!frame) return;
        std::lock_guard<std::mutex> hold(calls.guard);
        auto &v = calls.frames;
        v.erase(std::find(v.begin(), v.end(), frame));
    }
};
static Calls testSaves;
// Studio keeps the place for itself while it copies it for recovery, for seconds in a large one. As
// on Windows (plugins.rs, `copy_waits`), a copy that takes longer than anybody would notice waits
// until nobody works, and gives way to whoever comes meanwhile. All times are in nanoseconds.
constexpr uint64_t longCopy = 400 * NSEC_PER_MSEC;
static uint64_t clockNow() { return clock_gettime_nsec_np(CLOCK_MONOTONIC); }
static std::atomic<uint64_t> lastWork, lastEdit, lastActive; // somebody asked, the place changed, Studio was not at rest
static std::atomic<bool> reportedEdit;
static std::atomic<uint64_t> firstEdit, copiedEdit; // the first in no copy, and that of the copy at work
static std::atomic<uint64_t> copyTook; // how long the last whole copy kept the place
static std::atomic<uint64_t> copyBegan; // 0 if the one at work can't give way
static std::atomic<uint64_t> copySince; // when it got the place
static std::atomic<uintptr_t> copyFrame; // of its worker
static std::atomic<bool> gaveWay;
extern "C" void worked() { lastWork = clockNow(); reportedEdit = false; }
static bool overdue(uint64_t now) {
    uint64_t since = firstEdit, ms = copyTook / NSEC_PER_MSEC;
    return copyTook >= longCopy && since && now >= since + std::min<uint64_t>(ms * ms / 32, 300000) * NSEC_PER_MSEC;
}
static bool copyWaits(uint64_t now) {
    auto quiet = std::min<uint64_t>(std::max<uint64_t>(copyTook, NSEC_PER_SEC), 5 * NSEC_PER_SEC);
    return copyTook >= longCopy && !overdue(now) && now < std::max({lastWork.load(), lastEdit.load(), lastActive.load()}) + quiet;
}
// Studio's own result for a save that somebody cancels. Any other would be reported as a failure.
static void cancelCopy(char *result) {
    if (lacks("cancelCopy")) return;
    auto &failed = result[at(0x1875b64, 0x38)];
    if (failed) ((void (*)(void *))(base + 0x1651364))(result + at(0x1875b3c, 0x10));
    failed = result[at(0x1875b6c, 0x40)] = result[at(0x1875b74, 0x4c)] = 0;
}
// The same as for a copy with nothing new in it, about which Studio says nothing.
static void unneeded(char *result) {
    if (lacks("unneeded")) return;
    *(uint32_t *)result = 1;
    result[at(0x1871998, 0x4)] = 1;
}
static bool givesWay() {
    uint64_t began = copyBegan;
    if (lacks("givesWay") || !began || lastWork < began || !copyFrame || clockNow() < copySince + longCopy || !calledFrom(copyFrame)) return false;
    gaveWay = true;
    // A test that starts meanwhile wants it whole.
    return copyBegan || (gaveWay = false);
}
extern "C" void writePlace(char *save) {
    auto root = getenv("RENIUM_EDIT_HOME");
    auto &file = *(const Array *)(save + at(0x7141918, 0x18));
    bool forTest;
    @autoreleasepool {
        forTest = root && [string(file) isEqualToString:[@(root) stringByAppendingPathComponent:@"Documents/Roblox/server.rbxl"]];
    }
    ActiveCall fast(testSaves, forTest ? (uintptr_t)__builtin_frame_address(0) : 0);
    if (forTest) startServer(requestedPlayers.exchange(0));
    ((decltype(&writePlace))(base + 0x71418d4))(save);
    // Writing can succeed but replacing server.rbxl can still fail.
    if (forTest && *(uint64_t *)(save + at(0x71418f8, 0x180))) cancelServer();
}
// Studio's object that has the tests which are asked for. Without a place there is no server, and
// Studio left it at a dialog: the call for the test went on waiting, and with it every later one.
static struct { std::atomic<void *> service; std::atomic<bool> begins, failed, pressed; } testCall;
// The servers which this Studio started, and for which test each of them.
struct Child { uint64_t start; unsigned test; };
static std::mutex childrenGuard;
static std::map<pid_t, Child> children;
static unsigned askedTest;
static pid_t testServer; // the first process of that test
static void testFailed() {
    if (testCall.service) ((void (*)(void *))(base + 0x2371d58))(testCall.service);
}
// Studio has the test here from the moment that it takes the request until the test is over.
static bool hasTest(void *service) { return *(void **)((char *)service + at(0x23713e0, 0x318)); }
static bool takeTest(void *service) {
    std::lock_guard<std::mutex> hold(childrenGuard);
    if (testCall.pressed) return false;
    if (!hasTest(service)) {
        ++askedTest;
        testServer = 0;
    }
    testCall.service = service;
    testCall.failed = false;
    testCall.begins = true;
    return true;
}
bool editRuns();
extern "C" void askTest(void *service, void *request) {
    // Studio replaces the caller's callbacks before it marks the test busy.
    // Let it finish that step so it refuses a simultaneous start itself.
    static uintptr_t guard = 1;
    StudioLock hold(guard);
    // If Edit itself runs, Studio silently drops Play and Run. If the driver pressed first,
    // Studio can start both tests. Give the script Studio's own refusal in either case.
    bool local = *(unsigned *)((char *)request + at(0x2371450, 0x90)) < 2;
    if ((local && editRuns()) || !takeTest(service)) {
        static uintptr_t taken[256];
        taken[at(0x23713e0, 0x318) / 8] = 1;
        return ((decltype(&askTest))(base + 0x2371370))(taken, request);
    }
    ((decltype(&askTest))(base + 0x2371370))(service, request);
    testCall.begins = false;
    if (testCall.failed.exchange(false)) testFailed();
}
static void noServer() {
    // What starts the test can still be at work around this. The end of the test frees it.
    if (testCall.begins) testCall.failed = true;
    else testFailed();
}
static bool changeTestCopy(const std::string &dir, const std::string &place) {
    if (rename(place.c_str(), (dir + "/source").c_str())) return false;
    auto changed = dir + "/changed", refused = dir + "/refused";
    auto end = clock_gettime_nsec_np(CLOCK_MONOTONIC) + 130ull * NSEC_PER_SEC;
    while (!access(dir.c_str(), F_OK) && access(refused.c_str(), F_OK) && clock_gettime_nsec_np(CLOCK_MONOTONIC) < end) {
        if (!access(changed.c_str(), F_OK)) return !rename(changed.c_str(), place.c_str());
        usleep(2000);
    }
    return false;
}
extern "C" bool saveServer(void *action) {
    auto folder = takeTestCopy(false);
    bool saved = ((decltype(&saveServer))(base + 0x1e74ba0))(action);
    if (saved && !folder.empty() && !changeTestCopy(folder, std::string(getenv("RENIUM_EDIT_HOME")) + "/Documents/Roblox/server.rbxl")) {
        cancelServer();
        saved = false;
    }
    if (!saved) noServer();
    return saved;
}

// The job carries the same request whose kind Studio checks when it
// compares a recovery copy (kind zero) with the previous one.
struct SaveResult { uintptr_t fields[10]; };
static bool isRecovery(const char *request) { return !*(const uint32_t *)(request + at(0x18718ec, 0x8)); }
extern "C" SaveResult saveLocal(const char *const *job, void *model) {
    bool recovery = isRecovery(job[at(0x1875710, 0x8) / sizeof(void *)]);
    if (!recovery) savesChanges(model);
    auto frame = recovery ? (uintptr_t)__builtin_frame_address(0) : 0;
    ActiveCall fast(testSaves, frame);
    auto start = clockNow();
    if (recovery) {
        copySince = start;
        copyFrame = frame;
    }
    auto result = ((decltype(&saveLocal))(base + 0x18756b0))(job, model);
    if (recovery) {
        copyFrame = 0;
        uint64_t took = clockNow() - start, last = copyTook;
        // Nobody knows yet how long a whole one takes, if the first gave way.
        copyTook = !gaveWay ? took : last ? std::max(last, took) : 2 * took;
        if (gaveWay) cancelCopy((char *)&result);
    }
    return result;
}
// Copies the place for Roblox and sends it. Before that Studio asks who edits it and sends its new parts.
extern "C" void uploadPlace(void *serializer, void *model, const void *url, uintptr_t from, uintptr_t done, uintptr_t more) {
    savesChanges(model, true);
    ((decltype(&uploadPlace))(base + 0x8697e5c))(serializer, model, url, from, done, more);
}
extern "C" size_t compressChunk(void *dst, size_t cap, const void *src, size_t len, int level) {
    if (level == 9) {
        // Studio lets go of the place and takes this for a save that failed.
        if (givesWay()) throw std::runtime_error("the place is wanted");
        if (testSaves.here()) level = 1;
    }
    return ((decltype(&compressChunk))(base + 0x2d73fd8))(dst, cap, src, len, level);
}

// When a process began. None for one that has ended.
static uint64_t processStart(pid_t pid) {
    proc_bsdinfo info;
    if (proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, &info, sizeof info) != sizeof info ||
        info.pbi_flags & PROC_FLAG_INEXIT || info.pbi_status == SZOMB) return 0;
    return info.pbi_start_tvsec * USEC_PER_SEC + info.pbi_start_tvusec;
}
// Studio watches each local test process until its exit handler cancels the
// source. Give back the creator's reference once the handler is finished.
extern "C" void watchChild(dispatch_source_t source) {
    auto pid = (pid_t)dispatch_source_get_handle(source);
    // A server also watches the Studio that started it.
    if (pid != getppid()) {
        std::lock_guard<std::mutex> hold(childrenGuard);
        auto start = processStart(pid);
        auto &child = children[pid];
        // Studio watches a server once more when its test ends, which can be after the next one was asked for.
        if (!child.start || (start && start != child.start)) {
            child = {start, askedTest};
            if (!testServer) testServer = pid;
        }
    }
    dispatch_source_set_cancel_handler(source, ^{
        endTestRendering();
        dispatch_release(source);
    });
    dispatch_resume(source);
}
// EndTest gives a script the result while the server still closes. What that server then tells and its
// exit ended the test which the script had started next: Studio's messages don't say whose end it was.
// It is this test's once its own server is gone. Its players can still be closing, and Studio says it once.
static bool serverRunning() {
    auto start = testServer ? processStart(testServer) : 0;
    return start && start == children[testServer].start;
}
extern "C" void childrenGone(void *service) {
    {
        std::lock_guard<std::mutex> hold(childrenGuard);
        if (!testServer || serverRunning()) return;
    }
    ((decltype(&childrenGone))(base + 0x2371e6c))(service);
}
// Edit has the home of the session. The programs of a test with a server of its own have others.
static bool testProgram() {
    static const bool apart = strcmp(getenv("HOME"), getenv("RENIUM_EDIT_HOME"));
    return apart;
}
static std::atomic<bool> stopAsked; // for the test in this program
extern "C" void scriptsGoOn();
static void endFromAction(void *const *to, const void *name, const void *text, const char *sender) {
    // Only what comes from another process has a number.
    if (sender[at(0x27df430, 0xc)]) {
        std::lock_guard<std::mutex> hold(childrenGuard);
        auto child = children.find(*(const pid_t *)(sender + at(0x27df43c, 0x8)));
        if (child != children.end() && child->second.test != askedTest) return;
    }
    if (testProgram()) {
        stopAsked = true;
        scriptsGoOn();
    }
    ((decltype(&endFromAction))(base + 0x82a2e0c))(to, name, text, sender);
}

// What a test's server asks for and what it ends with wait for Qt's thread with nothing but the test's
// address. Stop's own steps can destroy the test before that. As in the Windows build (closing.rs).
static std::mutex goneGuard;
static std::vector<void *> goneTests; // until another test is made at the same address
extern "C" void hearServer(void *test) {
    {
        std::lock_guard<std::mutex> hold(goneGuard);
        goneTests.erase(std::remove(goneTests.begin(), goneTests.end(), test), goneTests.end());
    }
    ((decltype(&hearServer))(base + 0x82a0df4))(test);
}
static void deleteTest(void *test) {
    {
        std::lock_guard<std::mutex> hold(goneGuard);
        goneTests.push_back(test);
    }
    ((decltype(&deleteTest))(base + 0x82a2140))(test);
}
static bool testGone(void *test) {
    std::lock_guard<std::mutex> hold(goneGuard);
    return std::find(goneTests.begin(), goneTests.end(), test) != goneTests.end();
}
static void giveArguments(void *const *test, const void *name, uintptr_t number, const void *text, const void *sender) {
    if (!testGone(*test)) ((decltype(&giveArguments))(base + 0x82a3834))(test, name, number, text, sender);
}
static void noteTest(const std::string &word, bool first = false) {
    if (auto root = getenv("RENIUM_EDIT_HOME")) {
        auto list = std::string(root) + "/test-processes";
        if (auto file = fopen(list.c_str(), first ? "w" : "a")) {
            fprintf(file, "%s\n", word.c_str());
            fclose(file);
        }
    }
}
static void takeResult(void *const *test, const void *name, uintptr_t number, const void *text, const void *sender) {
    if (testGone(*test)) return;
    // Tell the driver before Studio wakes the script waiting for this result.
    noteTest("ending");
    ((decltype(&takeResult))(base + 0x82a3a80))(test, name, number, text, sender);
}
// A test that Studio's own Stop ends gives its script no value. Ours ends it with this one (mac.luau),
// which lies in the std::string itself. Behind the value Studio notes whether there is one.
extern "C" void giveResult(void *test, char *value) {
    bool &there = *(bool *)(value + at(0x82a28c8, 0x50));
    if (there && !memcmp(value + 16, "ReniumStop", 11)) there = false;
    ((decltype(&giveResult))(base + 0x82a0420))(test, value);
}

// A test's server ends when it closes its place. A game that calls EndTest in its first moments can be faster than
// Studio is with opening that. Then Studio closes nothing, and the server stayed for good: EndTest works once, so a
// Stop came to nothing as well. As in the Windows build (server_ending), ask until the place is closed. Closing waits,
// which Studio only does in one of its tasks, so let it start one.
struct Closed { uint16_t closed; uintptr_t why[5]; };
static Closed closePlaces(void *closer, uintptr_t how) {
    static bool waits; // Qt's thread
    auto result = ((decltype(&closePlaces))(base + 0x173f650))(closer, how);
    if (testProgram() && !waits && result.closed != at(0x173fb78, 0x100)) {
        waits = true;
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC / 20), dispatch_get_main_queue(), ^{
            waits = false;
            ((void (*)(void *, uintptr_t))(base + 0x173daa4))(closer, how); // PlaceCloser::scheduleCloseAllPlaces
        });
    }
    return result;
}

static std::atomic<int> serverError; // of a server which didn't start
// The launcher keeps just the PID. Without a handler Foundation queues a
// notification on the launching worker's run loop, which never runs.
extern "C" void finishLaunch(void *pool, NSTask *task) {
    if (task.running) task.terminationHandler = ^(NSTask *) {};
    [task release];
    ((void (*)(void *))(base + 0x2f280e0))(pool);
    // Studio only notes in its log that the server didn't start.
    if (int error = serverError.exchange(0)) {
        printError(std::string("launch of the Server process failed: ") + strerror(error));
        noServer();
    }
}

// Studio asks Foundation for its path on a worker without a pool.
__attribute__((used)) static std::string serverPath() __asm__("_serverPath");
static std::string serverPath() {
    @autoreleasepool {
        return ((std::string (*)())(base + 0x72781ac))();
    }
}

// Load a test server while Studio writes the place, and the players while
// their server loads it. Each gets the real command from its own parent.
struct ChildStart {
    pid_t pid;
    std::atomic<int> socket{-1};
};
static std::map<std::string, ChildStart> starting;
static ChildStart serverStart;
static int fromServer = -1;

// All players can read the previous join. Only the first needs to update
// the shared disk cache. Let the others take Studio's no-storage path on
// the two writes and the final index update.
static bool skipJoinWrites;
extern "C" void *joinStorage(const char *table) {
    return skipJoinWrites ? nullptr : ((decltype(&joinStorage))(base + 0x343e4a8))(table);
}

static const char *argument(char *const args[], const char *key) {
    for (int i = 1; args[i] && args[i + 1]; ++i)
        if (!strcasecmp(args[i], key)) return args[i + 1];
    return "";
}

// A server and its players can use whole pages of the editor's decoded sounds.
// So can the client of a Solo. FMOD still owns all the buffers. After decoding and before
// playback, let the kernel share equal pages and give the mixer its own copy on the first write.
struct SamplePages {
    mach_vm_address_t begin;
    unsigned size;
};
static std::mutex sampleLock;
static std::map<void *, SamplePages> samples;
static std::multimap<unsigned, mach_vm_address_t> offered;
static bool receiving;

static SamplePages wholePages(mach_vm_address_t data, size_t size) {
    auto begin = round_page(data);
    return {begin, (unsigned)(trunc_page(data + size) - begin)};
}
static bool takePages(SamplePages own, mach_vm_address_t from) {
    return !memcmp((void *)own.begin, (void *)from, own.size) && !mach_vm_copy(mach_task_self(), from, own.size, own.begin);
}
static std::atomic<unsigned> taken;
static void useOffered(SamplePages own) {
    std::lock_guard<std::mutex> hold(sampleLock);
    auto range = offered.equal_range(own.size);
    for (auto i = range.first; i != range.second; ++i) {
        if (!takePages(own, i->second)) continue;
        ++taken;
        return;
    }
}

extern "C" int sampleReady(char *sample, int position) {
    if (*(uintptr_t *)sample == base + 0xcb17568) { // SampleSoftware
        auto owner = *(void **)(sample + at(0x3aff118, 0x168));
        auto data = *(mach_vm_address_t *)(sample + at(0x3aff12c, 0x160));
        auto size = *(unsigned *)(sample + at(0x3aff0ec, 0x48));
        if (owner && size >= 65536 && data - (mach_vm_address_t)owner <= 144) {
            auto own = wholePages(data, size);
            if (receiving) useOffered(own);
            else {
                std::lock_guard<std::mutex> hold(sampleLock);
                for (auto &row : samples)
                    if (row.second.size == own.size && row.second.begin != own.begin && takePages(own, row.second.begin)) break;
                samples[owner] = own;
            }
        }
    }
    return ((decltype(&sampleReady))(base + 0x3b0cd20))(sample, position);
}
extern "C" void dropSample(void *pool, void *memory, const char *path, unsigned line) {
    if (!receiving) {
        std::lock_guard<std::mutex> hold(sampleLock);
        samples.erase(memory);
    }
    ((decltype(&dropSample))(base + 0x3af9594))(pool, memory, path, line);
}

// Edit keeps the texts of scripts, the data of meshes for the physics and the points of their hulls in blocks that a
// test's server and players map too, as in the Windows build (source.rs). They read or work out the same again, and use
// Edit's after comparing every byte. Studio only reads them.
struct Piece { uint32_t key, at, size; }; // at: in steps of 16 bytes
struct Pack {
    char *begin;
    size_t room, used;
    std::vector<Piece> pieces; // in the order they lie in
};
static std::mutex packLock;
[[clang::no_destroy]] static std::vector<Pack> packs;
// Edit's in a server or player. The list, by key, goes once nothing more comes.
static struct { const Piece *first, *last; const char *begin, *end; } edits;

static bool byKey(const Piece &a, const Piece &b) { return a.key < b.key; }
static uint32_t keyOf(const char *data, size_t size) {
    uint64_t sum = size, word;
    for (size_t i = 0; i < size; i += 8) {
        word = 0;
        memcpy(&word, data + i, std::min(size - i, sizeof word));
        sum = (sum ^ word) * 0x9e3779b97f4a7c15;
        sum ^= sum >> 32;
    }
    return (uint32_t)sum;
}
// The same bytes in a pack, or null.
static const char *keepBytes(const char *data, size_t size) {
    if (size > INT_MAX) return nullptr;
    Piece piece{keyOf(data, size), 0, (uint32_t)size};
    std::lock_guard<std::mutex> hold(packLock);
    if (receiving) {
        auto same = std::equal_range(edits.first, edits.last, piece, byKey);
        for (auto i = same.first; i != same.second; ++i) {
            auto at = edits.begin + i->at * 16ul;
            if (i->size != size || memcmp(at, data, size)) continue;
            ++taken;
            return at;
        }
        return nullptr;
    }
    auto room = (size + 15) & ~15ul;
    if (packs.empty() || packs.back().room - packs.back().used < room) {
        mach_vm_address_t at = 0;
        auto all = std::max(1ul << 20, round_page(room));
        if (mach_vm_allocate(mach_task_self(), &at, all, VM_FLAGS_ANYWHERE)) return nullptr;
        packs.push_back({(char *)at, all, 0, {}});
    }
    auto &pack = packs.back();
    auto to = pack.begin + pack.used;
    memcpy(to, data, size);
    piece.at = uint32_t(pack.used / 16);
    pack.pieces.push_back(piece);
    pack.used += room;
    return to;
}
static std::vector<Pack>::iterator packOf(const char *data) {
    return std::find_if(packs.begin(), packs.end(), [&](Pack &p) { return data >= p.begin && data < p.begin + p.room; });
}
static bool isPacked(const char *data) {
    if (receiving) return data >= edits.begin && data < edits.end;
    std::lock_guard<std::mutex> hold(packLock);
    return packOf(data) != packs.end();
}
// Whether these bytes were in a pack. Their pages go back once nothing else is on them.
static bool dropBytes(const char *data) {
    if (receiving) return isPacked(data);
    std::lock_guard<std::mutex> hold(packLock);
    auto pack = packOf(data);
    if (pack == packs.end()) return false;
    auto &pieces = pack->pieces;
    auto place = uint32_t((data - pack->begin) / 16);
    auto piece = std::lower_bound(pieces.begin(), pieces.end(), place, [](const Piece &p, uint32_t at) { return p.at < at; });
    if (piece == pieces.end() || piece->at != place) return true;
    auto first = trunc_page((size_t)(data - pack->begin)), last = round_page(data - pack->begin + piece->size);
    piece = pieces.erase(piece);
    if (pieces.empty()) {
        mach_vm_deallocate(mach_task_self(), (mach_vm_address_t)pack->begin, pack->room);
        packs.erase(pack);
        return true;
    }
    if (piece != pieces.begin()) first = std::max(first, round_page(piece[-1].at * 16ul + piece[-1].size));
    if (piece != pieces.end()) last = std::min(last, trunc_page(piece->at * 16ul));
    else if (&*pack == &packs.back()) last = std::min(last, trunc_page(pack->used));
    if (first < last) mmap(pack->begin + first, last - first, PROT_READ | PROT_WRITE, MAP_ANON | MAP_PRIVATE | MAP_FIXED, -1, 0);
    return true;
}

static void freePoints(const char *points) { ((decltype(&freePoints))(base + 0x42d7234))(points); }
extern "C" char *hullPoints(char *hull, const void *from, size_t count) {
    ((decltype(&hullPoints))(base + 0x46786d8))(hull, from, count);
    auto &points = *(const char **)(hull + at(0x4678758, 8));
    auto size = *(size_t *)(hull + at(0x467873c, 0x10)) * 48; // three vectors for each four points
    if (auto same = size ? keepBytes(points, size) : nullptr) freePoints(std::exchange(points, same));
    return hull;
}
extern "C" void dropPoints(const char *points) {
    if (!dropBytes(points)) freePoints(points);
}

// One read-only snapshot per test: how much there is, the lengths of the sounds, the pieces by their keys and then,
// from the next page on, the sounds and the packs. Both copies are virtual. Leave partial pages of a sound with the
// original allocation.
struct Offer { uint32_t samples, pieces; };
struct SampleSet {
    mach_port_t port = MACH_PORT_NULL;
    memory_object_size_t size = 0;
    void close() const { if (port) mach_port_deallocate(mach_task_self(), port); }
};
static SampleSet snapshot() {
    std::lock_guard<std::mutex> hold(sampleLock), too(packLock);
    std::vector<SamplePages> rows;
    std::vector<Piece> pieces;
    for (auto &row : samples) rows.push_back(row.second);
    Offer offer{(uint32_t)rows.size(), 0};
    uint32_t before = 0;
    for (auto &pack : packs) {
        for (auto piece : pack.pieces) pieces.push_back({piece.key, piece.at + before, piece.size});
        rows.push_back({(mach_vm_address_t)pack.begin, (unsigned)round_page(pack.used)});
        before += rows.back().size / 16;
    }
    if (rows.empty()) return {};
    offer.pieces = (uint32_t)pieces.size();
    std::sort(pieces.begin(), pieces.end(), byKey);
    auto task = mach_task_self();
    SampleSet result;
    auto head = round_page(sizeof offer + offer.samples * sizeof(unsigned) + pieces.size() * sizeof(Piece));
    result.size = head;
    for (auto &row : rows) result.size += row.size;
    mach_vm_address_t start = 0;
    if (mach_vm_allocate(task, &start, result.size, VM_FLAGS_ANYWHERE)) return {};
    *(Offer *)start = offer;
    auto lengths = (unsigned *)(start + sizeof offer);
    for (uint32_t i = 0; i < offer.samples; i++) *lengths++ = rows[i].size;
    std::copy(pieces.begin(), pieces.end(), (Piece *)lengths);
    auto p = start + head;
    for (auto span : rows) {
        if (mach_vm_copy(task, span.begin, span.size, p)) break;
        p += span.size;
    }
    auto size = result.size;
    if (p == start + size && mach_make_memory_entry_64(task, &result.size, start,
            VM_PROT_READ | MAP_MEM_VM_COPY, &result.port, MACH_PORT_NULL)) result.port = MACH_PORT_NULL;
    mach_vm_deallocate(task, start, size);
    return result;
}

// The spawn attributes refer to the parent's port names until posix_spawn.
// Give this child the snapshot only if the service slot was empty.
struct SamplePorts {
    mach_port_array_t ports = nullptr;
    mach_msg_type_number_t count = 0;
    bool available() {
        return !mach_ports_lookup(mach_task_self(), &ports, &count) && count > SERVICE_SLOT;
    }
    ~SamplePorts() {
        if (!ports) return;
        auto task = mach_task_self();
        for (unsigned i = 0; i < count; ++i) if (ports[i]) mach_port_deallocate(task, ports[i]);
        vm_deallocate(task, (vm_address_t)ports, sizeof(*ports) * count);
    }
    bool pass(mach_port_t port, posix_spawnattr_t *attr) {
        using Register = int (*)(posix_spawnattr_t *, mach_port_t *, uint32_t);
        static auto install = (Register)dlsym(RTLD_DEFAULT, "posix_spawnattr_set_registered_ports_np");
        if (!install || !available() || ports[SERVICE_SLOT]) return false;
        ports[SERVICE_SLOT] = port;
        int error = install(attr, ports, count);
        ports[SERVICE_SLOT] = MACH_PORT_NULL;
        return !error;
    }
};

// A later sound or text can do without. Retain no spare pages for it, once something came and nothing more does. A
// player waits for its server first. What this process compared counts as its own until the packs are mapped anew, at
// the same place.
static void endOffer(mach_vm_address_t start, unsigned seen, int waits) {
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC), dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{
        if (taken != seen || (!seen && waits)) return endOffer(start, taken, waits - 1);
        std::lock_guard<std::mutex> hold(sampleLock), too(packLock);
        offered.clear();
        edits.first = edits.last = nullptr;
        auto task = mach_task_self();
        auto begin = (mach_vm_address_t)edits.begin;
        auto size = edits.end - edits.begin;
        mach_vm_deallocate(task, start, begin - start);
        mach_vm_address_t again = 0;
        vm_prot_t now, most;
        if (!size || mach_vm_remap(task, &again, size, 0, VM_FLAGS_ANYWHERE, task, begin, true, &now, &most, VM_INHERIT_NONE)) return;
        mach_vm_remap(task, &begin, size, 0, VM_FLAGS_FIXED | VM_FLAGS_OVERWRITE, task, again, true, &now, &most, VM_INHERIT_NONE);
        mach_vm_deallocate(task, again, size);
    });
}
static SampleSet receiveSamples() {
    receiving = true;
    SampleSet set;
    auto size = getenv("RENIUM_SAMPLE_BYTES");
    if (!size) return {};
    set.size = strtoul(size, nullptr, 10);
    unsetenv("RENIUM_SAMPLE_BYTES");
    // Restore the empty slot before Studio starts its own helpers.
    SamplePorts inherited;
    if (!inherited.available() || !inherited.ports[SERVICE_SLOT]) return {};
    set.port = std::exchange(inherited.ports[SERVICE_SLOT], MACH_PORT_NULL);
    mach_vm_address_t start = 0;
    auto task = mach_task_self();
    if (mach_ports_register(task, inherited.ports, inherited.count) ||
        mach_vm_map(task, &start, set.size, 0, VM_FLAGS_ANYWHERE, set.port, 0, true,
                    VM_PROT_READ, VM_PROT_READ, VM_INHERIT_NONE)) {
        set.close();
        return {};
    }
    auto offer = (const Offer *)start;
    auto lengths = (const unsigned *)(offer + 1);
    auto pieces = (const Piece *)(lengths + offer->samples);
    auto p = round_page((mach_vm_address_t)(pieces + offer->pieces));
    for (uint32_t i = 0; i < offer->samples; i++) {
        offered.emplace(lengths[i], p);
        p += lengths[i];
    }
    edits = {pieces, pieces + offer->pieces, (const char *)p, (const char *)start + set.size};
    endOffer(start, 0, 24);
    return set;
}

static bool startChild(ChildStart &child, char *const args[], SampleSet bank) {
    char wait[] = "RENIUM_WAIT_FOR_PARENT=1";
    std::vector<char *> env;
    for (char **e = *_NSGetEnviron(); *e; ++e) env.push_back(*e);
    env.push_back(wait);
    int pair[2], yes = 1;
    if (socketpair(AF_UNIX, SOCK_STREAM, 0, pair)) return false;
    if (setsockopt(pair[1], SOL_SOCKET, SO_NOSIGPIPE, &yes, sizeof yes) ||
        fcntl(pair[1], F_SETFD, FD_CLOEXEC)) {
        close(pair[0]);
        close(pair[1]);
        return false;
    }
    posix_spawnattr_t attr;
    posix_spawnattr_init(&attr);
    posix_spawnattr_setflags(&attr, POSIX_SPAWN_CLOEXEC_DEFAULT);
    posix_spawn_file_actions_t files;
    posix_spawn_file_actions_init(&files);
    for (int fd = 0; fd < 3; ++fd) posix_spawn_file_actions_addinherit_np(&files, fd);
    posix_spawn_file_actions_adddup2(&files, pair[0], 3);
    pid_t pid;
    SamplePorts ports;
    char audio[64];
    if (bank.port && ports.pass(bank.port, &attr)) {
        snprintf(audio, sizeof audio, "RENIUM_SAMPLE_BYTES=%llu", (unsigned long long)bank.size);
        env.push_back(audio);
    }
    env.push_back(nullptr);
    int error = posix_spawn(&pid, args[0], &files, &attr, args, env.data());
    posix_spawn_file_actions_destroy(&files);
    posix_spawnattr_destroy(&attr);
    close(pair[0]);
    if (error) { close(pair[1]); return false; }
    child.pid = pid;
    child.socket = pair[1];
    return true;
}

static void cancelServer() {
    int fd = serverStart.socket.exchange(-1);
    if (fd < 0) return;
    // Studio never took this child. Closing the pipe ends its wait.
    pid_t pid = serverStart.pid;
    close(fd);
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{ waitpid(pid, nullptr, 0); });
}

static void startServer(int count) {
    cancelServer();
    if (!count || lacks("pluginChannel") || lacks("playerOptions")) return;
    char pid[24], players[16];
    snprintf(pid, sizeof pid, "%d", getpid());
    snprintf(players, sizeof players, "%d", count);
    const char *args[] = {(*_NSGetArgv())[0], "-task", "StartServer", "-editpid", pid,
        "-numTestServerPlayersUponStartup", players, "-port", "0", "-studiotestservicemode",
        "-parentPid", pid, "-instanceId", "StudioServer", nullptr};
    auto bank = snapshot();
    startChild(serverStart, const_cast<char *const *>(args), bank);
    bank.close();
}

static void startPlayers(const std::vector<char *> &args, SampleSet bank = {}) {
    auto command = args;
    int count = atoi(argument(args.data(), "-numTestServerPlayersUponStartup"));
    char role[32], parent[24], client[] = "StartClient";
    snprintf(parent, sizeof parent, "%d", getpid());
    for (int i = 2; args[i]; ++i) {
        if (!strcasecmp(args[i - 1], "-task")) command[i] = client;
        if (!strcasecmp(args[i - 1], "-instanceId")) command[i] = role;
        if (!strcasecmp(args[i - 1], "-parentPid")) command[i] = parent;
    }
    for (int i = 0; i < count; ++i) {
        snprintf(role, sizeof role, "StudioPlayer_%d", i);
        if (!startChild(starting[role], command.data(), bank)) break;
    }
}

// Give Studio its own child's PID, or let it launch normally if the
// child couldn't be started or went away before the command arrived.
static int launchChild(pid_t *pid, const char *path, const posix_spawn_file_actions_t *files,
                       const posix_spawnattr_t *attr, char *const args[], char *const env[]) {
    bool server = false, client = false, sent = false;
    if (pid && !strcmp(path, (*_NSGetArgv())[0])) {
        ChildStart *child = nullptr;
        auto role = argument(args, "-instanceId"), task = argument(args, "-task");
        if (!strcmp(task, "StartServer") && !strcmp(role, "StudioServer")) {
            server = true;
            child = &serverStart;
            // Edit is not on view now, and the server and its players need the room.
            releaseRenderer();
        }
        if (!strcmp(task, "StartClient")) {
            client = true;
            auto it = starting.find(role);
            if (it != starting.end()) child = &it->second;
        }
        int fd = child ? child->socket.exchange(-1) : -1;
        if (fd >= 0) {
            std::string bytes;
            for (int i = 0; args[i]; ++i) bytes.append(args[i], strlen(args[i]) + 1);
            size_t n = bytes.size();
            sent = write(fd, &n, sizeof n) == sizeof n && write(fd, bytes.data(), n) == (ssize_t)n;
            close(fd);
            if (sent) *pid = child->pid;
        }
    }
    int error = sent ? 0 : posix_spawn(pid, path, files, attr, args, env);
    if (server) serverError = error;
    // AddPlayers starts its instance numbers at zero again. Count launches from
    // the server so a player has its name before its place can take requests.
    if (!error && (server || client)) noteTest(std::to_string(*pid), server);
    return error;
}
__attribute__((used, section("__DATA,__interpose")))
static const struct { void *use, *orig; } playerAdapter = {(void *)launchChild, (void *)posix_spawn};

struct Launch {
    std::vector<char> bytes;
    std::vector<char *> args;

    void receive(int fd) {
        size_t n;
        if (recv(fd, &n, sizeof n, MSG_WAITALL) != sizeof n) _exit(0);
        bytes.resize(n);
        if (recv(fd, bytes.data(), n, MSG_WAITALL) != (ssize_t)n) _exit(0);
        close(fd);
        for (size_t i = 0; i < n; i += strlen(&bytes[i]) + 1) args.push_back(&bytes[i]);
        args.push_back(nullptr);
    }
};
static Launch serverCommand;
static dispatch_group_t serverReady;

// Studio binds the server's plugin channel to Edit before it takes its
// options for joining. Both need the editor's real launch arguments.
struct Parsed { uintptr_t fields[5]; };
static Parsed parseCommand(Launch &command) {
    if (serverReady) dispatch_group_wait(serverReady, DISPATCH_TIME_FOREVER);
    return ((Parsed (*)(int, char **))(base + 0x8498334))((int)command.args.size() - 1, command.args.data());
}
extern "C" void pluginChannel(void *channel, void *owner, void *options) {
    auto make = (decltype(&pluginChannel))(base + 0x1e92460);
    if (serverReady || fromServer >= 0) readTestScripts();
    if (!serverReady) return make(channel, owner, options);
    auto parsed = parseCommand(serverCommand);
    make(channel, owner, &parsed);
    ((void (*)(Parsed *))(base + 0x77ac))(&parsed);
}

// Studio assigns Player1, Player2, ... in connection order. Load in parallel,
// then let each join when the server has counted its predecessor. AddPlayers
// reuses the instance numbers, so use the same list of launches as the driver.
static void joinInOrder() {
    auto root = getenv("RENIUM_EDIT_HOME");
    if (!root) return;
    auto file = std::string(root) + "/test-processes";
    auto list = fopen(file.c_str(), "r");
    if (!list) return;
    int queue = kqueue(), before = -1, counted = 0; // the first PID is the server
    struct kevent event;
    EV_SET(&event, fileno(list), EVFILT_VNODE, EV_ADD | EV_CLEAR, NOTE_WRITE, 0, nullptr);
    bool found = false, ending = false;
    timespec limit{30, 0}; // a player that never arrives cannot hold the others forever
    bool watching = kevent(queue, &event, 1, nullptr, 0, nullptr) == 0;
    while (watching) {
        char line[64];
        while (fgets(line, sizeof line, list)) {
            int server, number;
            if (sscanf(line, "#%d:%d", &server, &number) == 2) {
                if (server == getppid()) counted = std::max(counted, number);
            } else if (*line == 'e') ending = true;
            else if (atoi(line) == getpid()) found = true;
            else if (!found) ++before;
        }
        if (ending || (found && before <= counted)) break;
        watching = kevent(queue, nullptr, 0, &event, 1, &limit) == 1;
        clearerr(list);
    }
    if (queue >= 0) close(queue);
    fclose(list);
}

extern "C" void playerOptions(void *dest, const void *source) {
    int fd = std::exchange(fromServer, -1);
    static bool joined;
    bool first = !std::exchange(joined, true);
    bool server = serverReady && first;
    Launch player;
    if (fd >= 0) player.receive(fd);
    if (first && !strcmp(argument(*_NSGetArgv(), "-task"), "StartClient")) joinInOrder();
    if (!server && fd < 0) return ((void (*)(void *, const void *))(base + 0x1e5c788))(dest, source);
    auto parsed = parseCommand(server ? serverCommand : player);
    ((void (*)(void *, Parsed *))(base + 0x8492118))(dest, &parsed);
    ((void (*)(Parsed *))(base + 0x77ac))(&parsed);
}

// An offset in what comes from a library, which every Studio has the same way. layout.py takes no
// other bare number for a field of Studio's.
constexpr int library(int offset) { return offset; }
// The number of a method of the view.
#ifndef RENIUM_PACKAGED
constexpr int slot(int was) {
    constexpr struct { int was, now; } numbers[] = {RENIUM_VIEW};
    for (auto n : numbers) if (n.was == was) return n.now;
    return was;
}
#endif
constexpr int METHODS = 96; // more than the view has
static char *parentOf(const char *o) { return *(char **)(o + at(0x2fd6490, 0x60)); }
char *providerOf(void *model) { return (char *)model + at(0x546df8c, 0x1f0); } // of its services

// Qt's first allocation has set up the scheduler. No other thread runs yet:
// startTest, which starts the first, has to come after this.
// Keep one slot per list in untouched groups and return the other pages
// to macOS. Studio gets the rest on demand if it empties all 16 lists.
extern "C" uintptr_t lastList = base + 0x2f29790;
struct SpareSlots {
    unsigned power, offset, stride, count;
    std::atomic<unsigned> used{0};
};
constexpr unsigned groupBytes = 504192;
static SpareSlots spares[] = {{11, 320, 3264, 64}, {8, 209216, 256, 1024}, {4, 471360, 16, 2048}};
static char *slotTable;
static char *unusedGroups[16];
static unsigned groupCount;
static bool unused(char *group) {
    for (auto &s : spares) {
        char *first = group + s.offset;
        if (((char **)group)[4 + s.power] != first) return false;
        for (unsigned i = 0; i < s.count; ++i) {
            char *p = first + i * s.stride;
            if (*(char **)p != (i + 1 == s.count ? nullptr : p + s.stride)) return false;
            for (unsigned j = 1; j < s.stride / sizeof(char *); ++j)
                if (((char **)p)[j] != (s.power == 11 && j == 3 ? p + 64 : nullptr)) return false;
        }
    }
    return true;
}
const bool spareGroups = [] {
    if (lacks("spareGroups") || strcmp(getprogname(), "ReniumEngine")) return false;
    auto scheduler = (char *)(base + 0xd1ee800);
    auto groups = *(char **)(scheduler + at(0x2f34738, 8));
    int size = at(0x2f346b4, 0x7b1000) + at(0x2f346b8, 0x7ff) + 1;
    if (!groups || size != 16 * groupBytes) return false;
    slotTable = groups;
    for (int i = 0; i < 16; ++i) {
        char *group = groups + i * groupBytes;
        if (!unused(group)) continue;
        mach_vm_address_t begin = round_page(uintptr_t(group) + spares[0].offset + spares[0].stride);
        auto end = trunc_page(uintptr_t(group) + groupBytes - 64);
        if (mach_vm_allocate(mach_task_self(), &begin, end - begin, VM_FLAGS_FIXED | VM_FLAGS_OVERWRITE)) continue;
        for (auto &s : spares) *(char **)(group + s.offset) = nullptr;
        unusedGroups[groupCount++] = group;
    }
    return true;
}();
// Use the very list Studio tried. Studio puts returned slots back on
// its own lists, so each reserved address is handed out here only once.
extern "C" void *takeSlot(uintptr_t head) {
    auto offset = head - uintptr_t(slotTable);
    if (offset >= 16 * groupBytes) return nullptr;
    for (auto &s : spares) {
        if (offset % groupBytes != (4 + s.power) * sizeof(void *)) continue;
        unsigned perGroup = s.count - 1, n = s.used.load(std::memory_order_relaxed);
        while (n < groupCount * perGroup) {
            if (!s.used.compare_exchange_weak(n, n + 1, std::memory_order_relaxed)) continue;
            auto p = (char **)(unusedGroups[n / perGroup] + s.offset + (1 + n % perGroup) * s.stride);
            p[0] = nullptr;
            if (s.power == 11) p[3] = (char *)p + 64;
            return p;
        }
    }
    return nullptr;
}

[[maybe_unused]] const bool startTest = [] {
    if (lacks("playerOptions") || strcmp(getprogname(), "ReniumEngine") ||
        !getenv("RENIUM_EDIT_HOME") || getenv("RENIUM_SIGN_IN")) return false;
    char **args = *_NSGetArgv();
    auto task = argument(args, "-task");
    if (getenv("RENIUM_WAIT_FOR_PARENT")) {
        unsetenv("RENIUM_WAIT_FOR_PARENT");
        fcntl(3, F_SETFD, FD_CLOEXEC);
        auto bank = receiveSamples();
        if (!strcmp(task, "StartClient")) {
            fromServer = 3;
            skipJoinWrites = strcmp(argument(args, "-instanceId"), "StudioPlayer_0") != 0;
            bank.close();
        } else {
            // The clients need the editor's plugin address from this command.
            serverReady = dispatch_group_create();
            dispatch_group_async(serverReady, dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
                serverCommand.receive(3);
                startPlayers(serverCommand.args, bank);
                bank.close();
            });
        }
    } else if (!strcmp(task, "StartServer") && !strcmp(argument(args, "-instanceId"), "StudioServer")) {
        startPlayers({args, args + *_NSGetArgc() + 1});
    }
    return true;
}();

using Object = std::shared_ptr<void>;
// With no start page to signal readiness, ask Studio to check the script
// bundle as it reads it instead of retaining every file for 15 seconds.
void onDemand(void *, const void *) {
    auto files = ((Object (*)())(base + 0x185288))();
    ((void (*)(void *))(base + 0x1858a8))(files.get());
}

// A test server or player already has its script loader when it connects
// to Edit. Read DataModelPatch while the rest of Studio starts. Both reads
// take the same lock on the configurer, so the first to it does the work.
struct Scripts { Object source, model; };
static std::atomic<void *> expectedPatch;

// Explicit prepare asks Edit to compile the place scripts for Run or Solo.
using Digest = std::array<char, CC_SHA256_DIGEST_LENGTH>;
static std::atomic_uint preparedCode;
static std::mutex codeLock;
static std::map<Digest, std::string> readyCode;
static void releaseCode(unsigned turn) {
    std::lock_guard<std::mutex> hold(codeLock);
    if (preparedCode.compare_exchange_strong(turn, 0)) readyCode.clear();
}

static struct TestScripts {
    void *loader;
    Object config;
    Scripts scripts;
} testScripts;
static Scripts loadScripts(void *loader, const Object &config) {
    return ((decltype(&loadScripts))(base + 0x18a5d8))(loader, config);
}
static void readTestScripts(bool prepare) {
    if (lacks("readTestScripts")) return;
    // Look up the existing configurer for Studio's scripts, without creating one.
    auto patch = ((std::shared_ptr<char> (*)(int, bool))(base + 0x194038))(4, false);
    if (!patch || (*(void ***)patch.get())[3] != (void *)onDemand) return;
    onDemand(nullptr, nullptr);
    static std::atomic_uint generation;
    auto turn = ++generation;
    if (prepare) preparedCode = turn;
    expectedPatch = patch.get();
    auto queue = dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0);
    dispatch_async(queue, ^{
        @autoreleasepool {
            StudioLock hold(*(uintptr_t *)(patch.get() + at(0x179640, 240)));
            auto loader = *(void **)(patch.get() + at(0x179654, 144));
            auto config = *(Object *)(patch.get() + at(0x17965c, 216));
            if (expectedPatch == patch.get() && loader && config &&
                (loader != testScripts.loader || config != testScripts.config)) {
                try {
                    auto got = loadScripts(loader, config);
                    if (got.source && got.model) testScripts = {loader, config, std::move(got)};
                } catch (...) {} // Studio retries on its own thread.
            }
        }
    });
    if (!prepare) return;
    // dispatch_after can add a second to the ten promised to the caller.
    auto timer = dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER, 0, DISPATCH_TIMER_STRICT, queue);
    dispatch_source_set_timer(timer, dispatch_time(DISPATCH_TIME_NOW, 10 * NSEC_PER_SEC), DISPATCH_TIME_FOREVER, 0);
    dispatch_source_set_event_handler(timer, ^{
        dispatch_source_cancel(timer);
        dispatch_release(timer);
        releaseCode(turn);
        if (generation != turn || expectedPatch != patch.get()) return;
        StudioLock hold(*(uintptr_t *)(patch.get() + at(0x179640, 240)));
        if (generation == turn) testScripts = {};
    });
    dispatch_resume(timer);
}
// Solo and Run ask for a copy of Edit after they make their models. Once
// the first model starts, recovery is out of the way and Edit can write
// that copy while Studio loads the scripts.
enum class Copy { Off, Starting, Waiting, Ready };
static std::atomic<Copy> playCopy;
__attribute__((used)) static Scripts cachedScripts(void *, const Object &, void *) __asm__("_cachedScripts");
static Scripts cachedScripts(void *loader, const Object &config, void *patch) {
    auto starting = Copy::Starting;
    playCopy.compare_exchange_strong(starting, Copy::Waiting);
    if (expectedPatch == patch) {
        expectedPatch = nullptr;
        auto ready = std::exchange(testScripts, {});
        if (ready.loader == loader && ready.config == config && ready.scripts.model) return std::move(ready.scripts);
    }
    return loadScripts(loader, config);
}

static std::atomic<void *> editModel;
static std::atomic<char *> watched;

// Both calls hold Edit's DataModel lock. The writer also supplies the
// place's four IDs and, when asked, the camera's CFrame.
struct PlayPlace {
    std::string bytes;
    char ids[28]{}, padding[8]{}, camera[49]{};
};
struct CopyRequest { bool camera; PlayPlace *out; };
static PlayPlace preparedPlace;
static bool copyForPlay;
static void writePlayPlace(const CopyRequest *request, char *model) {
    ((decltype(&writePlayPlace))(base + 0x839bc1c))(request, model);
}
static void preparePlace(char *model) {
    if (lacks("preparePlace") || playCopy != Copy::Waiting || model != watched) return;
    PlayPlace place;
    CopyRequest request{true, &place};
    try { writePlayPlace(&request, model); }
    catch (...) { playCopy = Copy::Off; return; }
    auto waiting = Copy::Waiting;
    if (!place.bytes.empty() && playCopy.compare_exchange_strong(waiting, Copy::Ready))
        preparedPlace = std::move(place);
}
static void fillPlace(const CopyRequest *request, char *model) {
    if (model != editModel) return writePlayPlace(request, model);
    auto place = std::exchange(preparedPlace, {});
    if (playCopy.exchange(Copy::Off) != Copy::Ready || model != watched)
        return writePlayPlace(request, model);
    request->out->bytes.swap(place.bytes);
    memcpy(request->out->ids, place.ids, sizeof place.ids);
    if (request->camera) memcpy(request->out->camera, place.camera, sizeof place.camera);
}
static void takePlace(const CopyRequest *request, char *model) {
    fillPlace(request, model);
    auto folder = takeTestCopy(true);
    auto &bytes = request->out->bytes;
    if (folder.empty() || bytes.empty()) return;
    auto file = folder + "/place";
    // Keep Studio's ids and camera. A cancelled test has no place to load.
    bool written = (std::ofstream(file) << bytes << std::flush).good();
    bytes.clear();
    if (!written || !changeTestCopy(folder, file)) return;
    std::ifstream changed(file, std::ios::ate);
    unlink(file.c_str());
    auto size = changed.tellg();
    if (size <= 0) return;
    bytes.resize(size);
    if (!changed.seekg(0).read(&bytes[0], size)) bytes.clear();
}
static bool copyLocalPlace() {
    canChangeSolo = !lacks("copyLocalPlace") &&
        at(0x839bce0, 8) == 8 && at(0x839bce4, 24) == 24 && at(0x839bcf8, 48) == 48 &&
        at(0x839bd20, 108) == 108 && replaceMethod(0xce46dd0, 0x839bc1c, (uintptr_t)takePlace);
    // Team Create supplies a different model to the writer. Only write ahead for local places.
    return canChangeSolo && *argument(*_NSGetArgv(), "--localPlaceFile");
}

void prepareModel(void *model);

void changeProvider(void *service, void *oldModel, void *model) {
    ((void (*)(void *, void *, void *))(base + 0x64269dc))(service, oldModel, model);
    // Studio attaches ContextActionService once before plugins run, including
    // on the Solo server which never binds a view.
    if (model) return prepareModel((char *)model - at(0x546df8c, 0x1f0));
    // Both the game and the client's core actions can keep the service and
    // its Lua callbacks alive after Stop. Wait for Studio to detach it.
    ((void (*)(void *))(base + 0x83515c))(service); // UnbindAllActions
    // The core bindings are a separate vector. Each begins with its name,
    // which UnbindCoreAction copies before erasing the binding.
    auto core = (const void *const *)((char *)service + at(0x83515c, 0x740) + at(0x4d39e30, 0x60));
    auto unbind = (void (*)(void *, const std::string &))(base + 0x835168);
    while (core[0] != core[1]) {
        auto end = core[1];
        unbind(service, *(const std::string *)core[0]);
        if (core[1] == end) break;
    }
}

// A MemoryMessageStream can close three times. Its peer reads only the
// first notification. A second one holds the peer in its own unread queue.
void closeStream(char *stream, uintptr_t what) {
    bool again = false;
    if (what == uintptr_t(-2)) { // close both directions
        static std::mutex guard;
        static std::map<char *, std::weak_ptr<void>> closed;
        std::lock_guard<std::mutex> hold(guard);
        for (auto i = closed.begin(); i != closed.end();) {
            if (i->second.expired()) i = closed.erase(i);
            else ++i;
        }
        again = !closed.emplace(stream, *(std::weak_ptr<void> *)(stream + 8)).second;
    }
    if (again) ((void (*)(void *))(base + 0x44bfff4))(stream); // local close still wakes readers
    else ((void (*)(void *, uintptr_t))(base + 0x44bff18))(stream, what);
}

// Studio asks a person about a plugin or a command that runs too long. What asks is in a list of
// the place and points at the place's monitor, which leaves it there when it closes. A test that
// stops closes its monitor before its scripts, so one that then ran out of time ended Studio.
static uintptr_t monitorsGuard = 1;
// Each with its place: another place's can get the memory of one that closed.
static auto &monitors = *new std::vector<std::array<void *, 2>>;
extern "C" void addMonitor(void *scripts, std::array<void *, 2> **asker) {
    {
        StudioLock hold(monitorsGuard);
        monitors.push_back(**asker);
    }
    ((decltype(&addMonitor))(base + 0x47bec50))(scripts, asker);
}
// Whether the script may go on. Without its monitor it ends like any other. So does one of a test that is to
// stop: nothing ends it while the question is open, and the Stop waited for each answer.
bool endsUnasked(char *l);
bool askMonitor(const std::array<void *, 2> *asker, char *thread, double began, int who) {
    if (endsUnasked(thread)) return false;
    StudioLock hold(monitorsGuard); // the monitor stays while Studio asks
    return std::count(monitors.begin(), monitors.end(), *asker) &&
        ((decltype(&askMonitor))(base + 0x29837bc))(asker, thread, began, who);
}
// After a question, the place's next step puts its monitor back. The monitor can close meanwhile.
static void stepMonitor(char *slot) {
    StudioLock hold(monitorsGuard);
    auto monitor = *(void **)(slot + at(0x298028c, 0x28));
    if (std::any_of(monitors.begin(), monitors.end(), [=](auto &open) { return open[0] == monitor; }))
        ((decltype(&stepMonitor))(base + 0x2983764))(slot);
}
// Only while Studio asks, so the monitor is there.
extern "C" void awaitStep(char *monitor, void *place) {
    ((decltype(&awaitStep))(base + 0x29801e8))(monitor, place);
    if (auto slot = *(char **)(monitor + at(0x29802a0, 8))) *(void **)(slot + at(0x2980258, 8)) = (void *)stepMonitor;
}
static void closeMonitor(char *object) {
    StudioLock hold(monitorsGuard);
    auto closed = [=](auto &monitor) { return monitor[0] == object + at(0x29867a4, 0x2e8); };
    monitors.erase(std::remove_if(monitors.begin(), monitors.end(), closed), monitors.end());
}
void deleteTestMonitor(char *object) {
    closeMonitor(object);
    ((void (*)(char *))(base + 0x2982ba8))(object);
}
void deleteEditMonitor(char *object) {
    closeMonitor(object);
    ((void (*)(char *))(base + 0x2982dd0))(object);
}

// ModerationService drops its timer handle on destruction. Only cancel the
// periodic callback when its weak reference can no longer reach the service.
void destroyService(char *service) {
    auto timer = (Object *)(service + at(0xb2fce4, 0xd8));
    auto data = (char *)timer->get();
    auto call = data + at(0x3108f8c, 0x28) - 32; // before the time between two calls
    if (data && *(uintptr_t *)(call + 24) == base + 0xcbdd27e &&
        *(void **)call == service && ((std::weak_ptr<void> *)call)->expired())
        ((bool (*)(Object *))(base + 0x3109334))(timer);
    ((void (*)(char *))(base + 0xb2edec))(service);
}

// The counters in Stats.FrameRateManager point at numbers inside it. A script
// can hold one after the renderer took the folder with it, as the game menu
// does, so a counter copies its number into a spare word of its own getter.
void keepNumber(char *folder, char *counter) {
    auto kind = *(uintptr_t *)counter; // TypedStatsItem of bool, int, unsigned, double
    if (kind != base + 0xcbab650 && kind != base + 0xcbab918 &&
        kind != base + 0xcc38cd8 && kind != base + 0xcc2ce10) return;
    auto number = (char **)(counter + at(0x5484790, 0xe0));
    if (uintptr_t(*number - folder) >= 0x200) return;
    memcpy(number + 1, *number, 8);
    *number = (char *)(number + 1);
}
// Studio calls these with the DataModel locked. Its own are empty.
void moveCounters(char *folder, void *parent) {
    auto list = *(Object ***)(folder + at(0x2fd6770, 0x70));
    if (parent || !list) return;
    for (auto child = list[0]; child != list[1]; child++) keepNumber(folder, (char *)child->get());
}

// A SurfaceGui holds the part that it is shown on, and a UIDragDetector what it is
// dragged in, each most often below what it holds. A game that takes them out of the
// world without Destroy, or never puts them there, left them behind after every test,
// with all that is in them, as crates/renium-backend/src/forget.rs describes. And once a
// detector was used, its state holds the detector. Note each that comes under another object.
struct Pinned { std::weak_ptr<void> self; bool drag; };
static std::mutex pinnedGuard;
static std::unordered_map<char *, Pinned> pinned;
static size_t mostPinned;
static void notePins(char *object, bool drag) {
    auto &self = *(std::weak_ptr<void> *)(object + 8);
    if (self.expired()) return;
    std::lock_guard<std::mutex> hold(pinnedGuard);
    auto &known = pinned[object];
    if (known.self.expired()) known = {self, drag};
    if (pinned.size() <= mostPinned) return;
    for (auto i = pinned.begin(); i != pinned.end();) i = i->second.self.expired() ? pinned.erase(i) : std::next(i);
    mostPinned = 2 * std::max<size_t>(pinned.size(), 512);
}
void moveSign(char *sign, void *what) {
    ((void (*)(char *, void *))(base + 0x63f32d8))(sign, what);
    notePins(sign, false);
}
void moveAd(char *sign, void *what) {
    ((void (*)(char *, void *))(base + 0xe844f8))(sign, what);
    notePins(sign, false);
}
void moveDrag(char *detector, void *what) {
    ((void (*)(char *, void *))(base + 0x2fdf86c))(detector, what);
    notePins(detector, true);
}
// A property of a UIDragDetector moves its element, drag or not, and scripts hear of each step. One of them
// can end the drag or take the detector out of its element. The steps that are left move nothing then. As in
// the Windows build, like `tableGoes` and `readSelectors`.
static void movesNothing() {}
static void (*const nothingMoves[8])() = {movesNothing, movesNothing, movesNothing, movesNothing, movesNothing, movesNothing, movesNothing, movesNothing};
extern "C" const void *const nobody = nothingMoves;
struct DragTo { float x, y, z; };
static bool hasElement(char *mover) { return *(void **)(*(char **)(mover + at(0x706619c, 0x8)) + at(0x70661a0, 0x18)); }
void moveByOffset(char *mover, DragTo to) {
    if (hasElement(mover)) ((decltype(&moveByOffset))(base + 0x706617c))(mover, to);
}
void moveByScale(char *mover, DragTo to) {
    if (hasElement(mover)) ((decltype(&moveByScale))(base + 0x7066abc))(mover, to);
}
// A SharedTable that goes lets go of those in it by calls in calls. One that goes inside another waits here.
void tableGoes(std::__shared_weak_count *table) {
    static thread_local std::vector<std::__shared_weak_count *> *going;
    if (going) {
        table->__add_weak();
        going->push_back(table);
        return;
    }
    std::vector<std::__shared_weak_count *> others;
    auto goes = (decltype(&tableGoes))(base + 0x4454ba4);
    going = &others;
    for (goes(table); !others.empty();) {
        auto next = others.back();
        others.pop_back();
        goes(next);
        next->__release_weak();
    }
    going = nullptr;
}
// The script of an object that moves before a StyleLink does can take the link out, which
// has heard of that. It still looked for the styles of the parent that it has no more.
void moveLink(char *link, void **moved) {
    bool alone = !*(void **)(link + at(0x512664, 0x60)) && *moved != link;
    ((void (*)(char *, void **))(alone ? base + 0x2fdf86c : base + 0x5125e4))(link, moved);
}
// As in spare.rs. An AnimationTrack that was made outside the place asks for its clip when it comes in.
// For an id that no asset can have Studio throws, as LoadAnimation does inside the place. No script waits
// here for that error, which ended Studio, so it goes to the output.
void trackComes(void *track, void *from, void *to) {
    try {
        ((decltype(&trackComes))(base + 0x5b47c3c))(track, from, to);
    } catch (const std::exception &error) {
        ((void (*)(int, const char *, ...))(base + 0x2f969c8))(3, "%s", error.what());
    }
}

// As in frame.rs. A task of a place tells a script what it asked to hear. If a Stop has taken the script
// by then, Studio throws where nobody catches it, which ended Studio. The tasks behind that one follow.
extern "C" void placeTasks(void *job) {
    static constexpr char gone[] = "Script that implemented this callback has been destroyed while calling ";
    for (;;) try {
        return ((decltype(&placeTasks))(base + 0x4977be4))(job);
    } catch (const std::runtime_error &error) {
        if (strncmp(error.what(), gone, sizeof gone - 1)) throw;
    }
}

// WorldRoot:StepPhysics notes which parts move and has a later task tell them, also those that a
// script has destroyed by then. The world says that they leave, but nothing here listened to it.
void partLeaves(char *steps, char *part, const void *, bool comes) {
    if (comes) return;
    StudioLock hold(*(uintptr_t *)(steps + at(0x38be6c, 0x28)));
    auto moved = steps + at(0x38be88, 0x30);
    char **found;
    if (!((bool (*)(char *, char **, char ***))(base + 0x38bf5c))(moved, &part, &found)) return;
    *found = (char *)-0x2000; // what this kind of set has in a place that is free again
    --*(int *)(moved + 8);
    ++*(int *)(moved + 12);
}

// The places of tests that have run, and how many places are being destroyed, with or
// without the memory.
static std::mutex testsGuard;
struct TestPlace { char *model; std::weak_ptr<void> self; uintptr_t id; };
static std::vector<TestPlace> places;
static std::atomic<unsigned> closing;

// Qt's thread opens a script a little after a plugin asked for it, and takes the lock of the script's
// place for that. A place that closes keeps its lock until Qt's thread has done its part, so both waited
// for each other, and one that had closed by then refused the lock with an error that nobody catches.
// As in the Windows build (closing.rs), a script of such a place is not opened any more.
static std::mutex opensGuard;
static std::condition_variable opened;
static void *opening;
static std::vector<void *> closed;
extern "C" void openTab(void *manager, Object *script, unsigned line) {
    auto object = script->get();
    auto model = object ? ((void *(*)(void *))(base + 0x4979370))(object) : nullptr;
    {
        std::lock_guard<std::mutex> hold(opensGuard);
        if (model && std::find(closed.begin(), closed.end(), model) != closed.end()) return;
        opening = model;
    }
    ((decltype(&openTab))(base + 0x847421c))(manager, script, line);
    std::lock_guard<std::mutex> hold(opensGuard);
    opening = nullptr;
    opened.notify_all();
}
static void lockClosing(char *manager) {
    auto model = *(void **)(manager + at(0x50f65f8, 0x20));
    {
        std::unique_lock<std::mutex> hold(opensGuard);
        closed.push_back(model);
        // Who asked for the lock first still gets it. That takes a moment.
        opened.wait_for(hold, std::chrono::milliseconds(200), [&] { return opening != model; });
    }
    ((decltype(&lockClosing))(base + 0x50f65d4))(manager);
}
// It looks a script up in the place that is on view. While a server closes there is none any more, and
// Studio looked it up all the same. Without a place there is no such script, and it opens nothing.
__attribute__((used)) static std::shared_ptr<void> scriptInPlace(void *, const Object *, void *) __asm__("_scriptInPlace");
static std::shared_ptr<void> scriptInPlace(void *provider, const Object *script, void *model) {
    if (!model) return nullptr;
    return ((decltype(&scriptInPlace))(base + 0x234934c))(provider, script, model);
}
static void forgetClosed(char *instance) {
    auto model = instance - at(0x497fd40, 0x1f0);
    {
        std::lock_guard<std::mutex> hold(testsGuard);
        for (auto &place : places) if (place.model == model) place.id = 0;
    }
    std::lock_guard<std::mutex> hold(opensGuard);
    closed.erase(std::remove(closed.begin(), closed.end(), model), closed.end());
}

void closePlace(void *instance) {
    closing++;
    ((void (*)(void *))(base + 0x497fd40))(instance);
    forgetClosed((char *)instance);
    closing--;
}
void deletePlace(void *instance) {
    closing++;
    ((void (*)(void *))(base + 0x497fd74))(instance);
    forgetClosed((char *)instance);
    closing--;
}

// Part them from what they hold where only they keep it: nobody else holds them or
// anything above them, so nobody can come to it any more. For a step of the edited
// place, which nobody else can change meanwhile, once no place of a test is left.
static void letGo() {
    struct Held { Object hold; char *object; std::vector<Object *> pins; char *top; };
    struct Group { bool others; std::vector<Held *> by; };
    std::vector<Held> held;
    {
        std::lock_guard<std::mutex> hold(pinnedGuard);
        for (auto i = pinned.begin(); i != pinned.end();) {
            auto object = i->first;
            if (auto self = i->second.self.lock()) {
                std::vector<Object *> pins;
                if (i->second.drag) {
                    pins = {(Object *)(object + at(0x706861c, 0x120)), (Object *)(object + at(0x7068688, 0x130))};
                    auto &state = *(Object *)(object + at(0x706975c, 0x210));
                    if (state.use_count() == 1)
                        for (int in : {0, at(0x7069c54, 0x10), at(0x706b7c0, 0x78)})
                            pins.push_back((Object *)((char *)state.get() + in));
                } else {
                    pins = {(Object *)(object + at(0x63f0338, 0x580))};
                }
                held.push_back({self, object, pins, object});
                ++i;
            } else {
                i = pinned.erase(i);
            }
        }
    }
    std::unordered_map<void *, std::vector<Held *>> holders;
    std::unordered_map<void *, Group> groups; // by the top of what they are in
    std::unordered_map<void *, long> ours;
    for (auto &h : held) {
        ours[h.object] = 1;
        for (auto pin : h.pins)
            if (*pin) holders[pin->get()].push_back(&h);
    }
    for (auto &h : held) {
        bool others = false;
        std::vector<Held *> by;
        for (char *up = h.top; up; ) {
            h.top = up;
            up = parentOf(up);
            auto known = holders.find(h.top);
            long all = (up != nullptr) + (ours.count(h.top) ? 1 : 0);
            if (known != holders.end()) {
                all += known->second.size();
                by.insert(by.end(), known->second.begin(), known->second.end());
            }
            others |= ((std::weak_ptr<void> *)(h.top + 8))->use_count() != all;
        }
        auto &group = groups[h.top];
        group.others |= others;
        group.by.insert(group.by.end(), by.begin(), by.end());
    }
    // What is held by something that stays, stays as well.
    for (bool again = true; again;) {
        again = false;
        for (auto &item : groups) {
            auto &group = item.second;
            if (group.others) continue;
            for (auto h : group.by) group.others |= groups[h->top].others;
            again |= group.others;
        }
    }
    for (auto &h : held)
        if (!groups[h.top].others)
            for (auto pin : h.pins) pin->reset();
}

struct MarkedScript { std::string_view text; size_t index; };
static thread_local MarkedScript lastScript;

// Only the immutable string alternative of SharedString can borrow these
// bytes. Studio still reads and verifies the entire model before interning.
struct PatchText {
    const uint32_t *offsets;
    size_t size;

    bool contains(const char *p) const { return (uintptr_t)p - (uintptr_t)offsets < size; }
    const char *stamp() const { return (const char *)offsets + size - 16; } // tells its patch from another version's

    const char *find(const std::string &text) const {
        if (offsets[0] < 8 || offsets[0] > size || offsets[0] % 4) return nullptr;
        size_t lo = 0, hi = offsets[0] / 4 - 1;
        while (lo < hi) {
            size_t mid = (lo + hi) / 2;
            size_t start = offsets[mid], end = offsets[mid + 1];
            if (start < offsets[0] || start >= end || end > size) return nullptr;
            auto bytes = (const char *)offsets + start;
            int order = text.compare(0, text.size(), bytes, end - start - 1);
            if (!order) return bytes[text.size()] == 0 ? bytes : nullptr;
            if (order < 0) hi = mid;
            else lo = mid + 1;
        }
        return nullptr;
    }

    // A mark is "renium", a NUL and the number of a text in eight digits.
    MarkedScript marked(const std::string &mark) const {
        if (mark.size() != 15 || memcmp(mark.data(), "renium", 7)) return {};
        auto i = strtoul(mark.data() + 7, nullptr, 16);
        if (i + 1 >= offsets[0] / 4) return {};
        return {{(const char *)offsets + offsets[i], offsets[i + 1] - offsets[i] - 1}, i};
    }
};

NSData *mapped(NSString *pack) {
    auto url = [NSBundle.mainBundle URLForResource:pack withExtension:@"pack"];
    return url ? [[NSData alloc] initWithContentsOfURL:url options:NSDataReadingMappedAlways error:nil] : nil;
}

const PatchText &patchText() {
    // A SharedString may outlive its game. Keep this read-only mapping until exit.
    static NSData *data = mapped(@"patch-text");
    static const PatchText pack{(const uint32_t *)data.bytes, data.length};
    return pack;
}

// Studio makes two tables of its interface's 27,000 English texts in every engine, 14 MB, and asks
// them for a thousand as it starts. All engines share the file from texts.py instead. Another
// language still has Studio's own table.
std::atomic<void *> englishTexts[2];

const uint32_t *studioTexts() {
    static NSData *data = mapped(@"studio-text");
    return (const uint32_t *)data.bytes;
}

const char *findText(int table, const char *key) {
    auto bytes = (const char *)studioTexts() + (table ? *studioTexts() : 4);
    auto rows = (const uint32_t *)bytes;
    size_t low = 0, high = rows[0] / 4 - 1;
    while (low < high) {
        auto middle = (low + high) / 2;
        auto row = bytes + rows[middle];
        int order = strcmp(key, row);
        if (!order) return row + strlen(row) + 1;
        if (order < 0) high = middle;
        else low = middle + 1;
    }
    return nullptr;
}

// Two messages are known by their English words and go no further: that a save waits for the recovery copy, and
// that the list of plugins, which we declined ourselves, did not come. So these are English in every language.
bool staysEnglish(const char *key) {
    return !strcmp(key, "Studio.App.LocalSaveHelper.AutoSaveInProgress") ||
           (getenv("RENIUM_NO_PLUGINS") && !strcmp(key, "Studio.App.PluginLoader.CloudLoadFailedFmt1"));
}

Array translateText(void *translator, const char *context, const char *key, const char *more, int n) {
    if (key && studioTexts() && staysEnglish(key))
        if (auto text = findText(0, key)) return utf8(text, (int)strlen(text));
    for (int table : {0, 1})
        // Studio gives back nothing but spaces before it looks at a table.
        if (key && englishTexts[table] == translator && key[strspn(key, " \t\n\v\f\r\x85\xa0")]) {
            auto text = findText(table, key);
            return utf8(text, text ? (int)strlen(text) : 0);
        }
    return ((decltype(&translateText))(base + 0x743f488))(translator, context, key, more, n);
}
// Studio makes its translators long before the view.
const bool textsMoved = !strcmp(getprogname(), "ReniumEngine") && replaceMethod(0xcd92098, 0x743f488, (uintptr_t)translateText);

// A new translator begins to read its table.
extern "C" void readTexts(void *translator, void *tasks, const Array &file, void *locale, const std::string &language) {
    auto path = string(file);
    int table = [path isEqual:@":/AllStringsUntranslated/AllStringsUntranslated.csv"] ? 0
        : [path isEqual:@":/AllStringsTranslated/studio_translations.csv"] && language == "en_US" ? 1 : 2;
    for (auto &one : englishTexts)
        if (one == translator) one = nullptr;
    // With this switch, off so far, Studio also reads the tables without asking the translators.
    auto direct = *(const bool *)(base + 0xcee8150);
    if (table < 2 && textsMoved && !direct && studioTexts()) englishTexts[table] = translator;
    else ((decltype(&readTexts))(base + 0x743da08))(translator, tasks, file, locale, language);
}

// A task can resume on a different worker between the header and any
// property. Only expand a mark read from our own mapped chunk.
struct ReadResult { uintptr_t words[4]; bool failed; };
bool inPackages(const char *bytes);
thread_local struct { const char *from; size_t size; } longText; // the last one read from there
extern "C" ReadResult readSource(char *reader, char *bytes, size_t count, std::string *out) {
    auto read = (ReadResult (*)(char *, char *, size_t))(base + 0x4b761a0);
    auto result = read(reader, bytes, count);
    if (result.failed) return result;
    auto from = *(const char **)(reader + at(0x4b761d4, 8));
    if (count == 15) {
        auto &pack = patchText();
        if (pack.contains(from) || inPackages(from)) {
            lastScript = pack.marked(*out);
            if (lastScript.text.data()) out->assign(lastScript.text);
        }
    } else if (count > 1 << 20 && inPackages(from)) longText = {from + *(size_t *)(reader + at(0x4b761e8, 0x18)) - count, count};
    return result;
}

// Both Solo models intern the same 91 MB of bundled scripts at each start.
// The last mark is only a hint. A task may have changed threads, so reuse
// Studio's key only after comparing the complete text with the mapped copy.
__attribute__((used)) static std::string scriptKey(const char *, size_t, size_t) __asm__("_scriptKey");
static std::string scriptKey(const char *text, size_t size, size_t bytes) {
    auto make = (decltype(&scriptKey))(base + 0x42bb684);
    auto mark = std::exchange(lastScript, {});
    if (receiving || bytes != 16 || mark.text.empty() || mark.text != std::string_view(text, size))
        return make(text, size, bytes);
    struct Key { std::atomic<__uint128_t> value{0}; };
    static std::vector<Key> keys(patchText().offsets[0] / 4);
    auto &key = keys[mark.index].value;
    auto value = key.load(std::memory_order_relaxed);
    if (value) return std::string((const char *)&value, sizeof value);
    auto result = make(text, size, bytes);
    if (result.size() == sizeof value) {
        memcpy(&value, result.data(), sizeof value);
        key.store(value, std::memory_order_relaxed);
    }
    return result;
}

// The texts of Roblox's own interface in all languages are one LocalizationTable, 1.8 MB, which takes 4.3 MiB once it
// is read. Each server and each client had it, and a server has no interface. So the table of a test's place only
// notes where in Studio's file, which all processes share, its text lies, and Studio reads that when something
// first looks for an entry. Studio itself keeps the text of a table that a script asked for, with a mark that it has it,
// until the table changes. Here the mark is there without a text, and the empty string's room has the note.
struct TableNote { const char *from; size_t size; uint8_t more[7], length; };
uintptr_t tableGate = 1;
struct { std::atomic<char *> table; std::atomic<uintptr_t> frame; } tableRead; // which one is read late, and by whom
bool readsTable(char *table) { return table == tableRead.table && calledFrom(tableRead.frame); }
TableNote &noteOf(char *table) { return *(TableNote *)(table + at(0xe00944, 0x190)); }
std::atomic<bool> &hasText(char *table) { return *(std::atomic<bool> *)(table + at(0xdff1fc, 0x1b0)); }
bool tableWaits(char *table) { return hasText(table) && !noteOf(table).length && inPackages(noteOf(table).from); }
extern "C" void keepTable(char *table, std::string *text) {
    auto last = longText;
    longText = {};
    if (!last.size || readsTable(table) || noteOf(table).length || text->size() != last.size || memcmp(text->data(), last.from, last.size))
        return ((decltype(&keepTable))(base + 0xe00a8c))(table, text);
    ((void (*)(char *))(base + 0xdff1ec))(table); // it has changed
    noteOf(table) = {last.from, last.size, {}, 0};
    hasText(table) = true;
}
// Nobody hears of a table that is only read late.
extern "C" void tellOfTable(char *table) {
    if (!readsTable(table)) ((decltype(&tellOfTable))(base + 0xdff1ec))(table);
}
// Every function of Studio's that looks into a table comes here as it begins: with the table, its index of entries or two tables.
extern "C" void openTable(char *table, char *other, int kind) {
    if (kind == 1) table -= at(0xe0072c, 0xf8);
    for (auto one : {table, kind == 2 ? other : table}) {
        if (!tableWaits(one) || readsTable(one)) continue;
        StudioLock hold(tableGate);
        if (!tableWaits(one)) continue;
        std::string text(noteOf(one).from, noteOf(one).size);
        tableRead.frame = (uintptr_t)__builtin_frame_address(0);
        tableRead.table = one;
        ((void (*)(char *, std::string *))(base + 0xe009e4))(one, &text);
        tableRead.table = nullptr;
        noteOf(one) = {};
        hasText(one) = false;
    }
}

// Studio keeps each text once in a process. This comes when a new one goes into that pool, first from whoever read it
// and then from our copy.
void moveText(void *to, std::string *from) {
    auto &pack = patchText();
    const char *same = nullptr;
    auto size = from->size();
    if (size >= 128 && !pack.contains(from->data()) && !(size >= 1024 && isPacked(from->data()))) {
        same = pack.find(*from);
        if (!same && size >= 1024) same = keepBytes(from->data(), size + 1);
    }
    if (!same) return ((decltype(&moveText))(base + 0x42e3160))(to, from);
    // arm64 libc++ long string. Leave the source owning its allocation.
    uintptr_t fields[] = {(uintptr_t)same, size, (1ul << 63) | (size + 1)};
    static_assert(sizeof(fields) == sizeof(std::string), "arm64 string layout");
    memcpy(to, fields, sizeof(fields));
}

// Each copy of the place in a test unpacks the text of all scripts from the
// patch, 18 MB to 91. The pack also has that chunk with a mark for each text.
// Studio has just read a chunk's header. If it is that one, and the bytes are
// those prepare.sh unpacked, make it an unpacked chunk at our address.
bool packedTexts(std::istream *stream, const uint32_t *header, const char *stamp) {
    if (memcmp(header, "PROP", 4)) return false;
    uint64_t there[2], sum = 0;
    memcpy(there, stamp, sizeof(there));
    if (there[0] != (header[1] | (uint64_t)header[2] << 32)) return false;
    auto at = stream->tellg();
    uint64_t words[8192];
    for (size_t left = header[1]; left;) {
        auto n = std::min(left, sizeof(words));
        words[(n - 1) / 8] = 0;
        if (!stream->read((char *)words, n)) break;
        for (size_t i = 0; i < (n + 7) / 8; i++) {
            sum = (sum ^ words[i]) * 0x9e3779b97f4a7c15;
            sum = sum << 29 | sum >> 35;
        }
        left -= n;
    }
    if (*stream && sum == there[1]) return true;
    stream->clear();
    stream->seekg(at);
    return false;
}
struct Chunk { uintptr_t data, end; };
bool partOf(std::istream *stream, uint32_t *header, Chunk &chunk);
extern "C" Chunk markedChunk(std::istream *stream, uint32_t *header, size_t view) {
    Chunk part{};
    auto &pack = patchText();
    if (partOf(stream, header, part) || view || pack.size < 24 || !packedTexts(stream, header, pack.stamp())) return part;
    auto file = (const char *)pack.offsets;
    auto start = pack.offsets[pack.offsets[0] / 4 - 1], size = uint32_t(pack.stamp() - file - start);
    // Studio adds its place in the file to the address, then goes on by SIZE.
    auto end = uintptr_t(stream->tellg());
    stream->seekg(-std::streamoff(size), std::ios::cur);
    header[1] = 0;
    header[2] = size;
    return {(uintptr_t)file + start - (end - size), end};
}

// Studio's own scripts, 58,000 with the folders they are in, take 33 MiB in each copy of the place that
// a test makes, though a server uses a fifth of them. Their file has been taken apart (patch_tree.rs in
// renium-prep). As in the Windows build (patch/tree.rs), a copy starts without what is in the packages,
// and Studio's own reader adds a package's contents when something first looks into it. Until then
// its list of children is one of ours: empty, with a mark where a list has the end of its room, and its
// place says which package it is. The functions of Studio's that look for children on behalf of a
// script look at that mark first (LOOKS in layout.py).
// The same goes for Studio's tools that move and turn parts, 7,000 modules in Edit and as many in the
// server of a Solo test. All but the one that selects need only a few of them until somebody takes them up.
struct Children { Object *begin, *end; uintptr_t room; }; // std::vector
struct Package { uint32_t model, size, inside, count, all; };
struct PatchTree {
    const char *bytes;
    size_t size;
    Children *waiting = nullptr;

    const uint32_t *words(size_t at = 0) const { return (const uint32_t *)(bytes + at); }
    uint32_t chunks() const { return words()[0]; }
    uint32_t packages() const { return words()[1]; }
    const uint32_t *chunk(uint32_t n) const { return words(8) + 2 * n; } // where it is: 0 in Studio's file, 1 nowhere
    const Package &package(uint32_t n) const { return ((const Package *)chunk(chunks()))[n]; }
    const char *stamp() const { return bytes + size - 16; }
};
// How many files there are, where each begins and ends, and then they, the patch first.
const std::vector<PatchTree> &patchTrees() {
    static NSData *data = mapped(@"patch-tree");
    static const auto trees = [] {
        std::vector<PatchTree> trees;
        auto start = (const uint32_t *)data.bytes;
        for (uint32_t i = 0; data.length > 24 && i < start[0]; i++) {
            auto at = start + 1 + 2 * i;
            trees.push_back({(const char *)start + at[0], at[1] - at[0]});
        }
        if (trees.empty() || memcmp(trees[0].stamp(), patchText().stamp(), 16)) return std::vector<PatchTree>{};
        uint32_t packages = 0;
        for (auto &tree : trees) packages += tree.packages();
        auto waiting = new Children[packages];
        std::fill_n(waiting, packages, Children{nullptr, nullptr, 1});
        for (auto &tree : trees) {
            tree.waiting = waiting;
            waiting += tree.packages();
        }
        return trees;
    }();
    return trees;
}
bool inPackages(const char *bytes) {
    auto &trees = patchTrees();
    return !trees.empty() && bytes >= trees[0].bytes && bytes <= trees.back().stamp();
}

// The lists of all packages share this owner. Their number never gets to zero, so it has no methods.
struct { void *methods = nullptr; std::atomic<long> owners{1l << 40}, weak{1l << 40}; } packageOwner;
Children *&childList(char *o) { return *(Children **)(o + at(0xd89780, 0x70)); }
// The file that what is below an instance waits in, if it does.
const PatchTree *waitsIn(char *o) {
    auto &trees = patchTrees();
    auto children = childList(o);
    if (!children || trees.empty() || children < trees[0].waiting) return nullptr;
    for (auto &tree : trees) if (children < tree.waiting + tree.packages()) return &tree;
    return nullptr;
}
bool isWaiting(char *o) { return waitsIn(o); }
// Goes through what Studio has read of a part and has the packages in it wait.
struct Hanging {
    const PatchTree &tree;
    const Package &part;
    const uint32_t *next = tree.words(part.inside); // their numbers in the order of the tree, each with its part
    const uint32_t *end = next + 2 * part.count;
    uint32_t count = 0;

    bool whole() const { return count == part.all && next == end; }
    void go(char *o) {
        auto own = count++;
        auto &children = childList(o);
        if (next == end || *next != own) {
            if (children)
                for (auto child = children->begin; child != children->end; ++child) go((char *)child->get());
        } else if (!children) {
            children = tree.waiting + next[1];
            *(void **)(&children + 1) = &packageOwner;
            next += 2;
        }
    }
};

// Who reads one of Studio's files in parts, or a package.
struct PartReader {
    std::istream *stream;
    const PatchTree *tree;
    const Package *package;
    std::vector<std::streamoff> chunks;
    uint32_t next = 0;
};
std::mutex partsLock;
[[clang::no_destroy]] std::vector<PartReader *> partReaders;
struct PartReading {
    PartReader *reader;
    explicit PartReading(PartReader &reader) : reader(&reader) {
        std::lock_guard<std::mutex> hold(partsLock);
        partReaders.push_back(this->reader);
    }
    ~PartReading() {
        std::lock_guard<std::mutex> hold(partsLock);
        partReaders.erase(std::find(partReaders.begin(), partReaders.end(), reader));
    }
};
PartReader *readerOf(std::istream *stream) {
    std::lock_guard<std::mutex> hold(partsLock);
    for (auto reader : partReaders) if (reader->stream == stream) return reader;
    return nullptr;
}
// The head of a binary model says how many classes and objects follow, and Studio makes room for all of them
// first. It has a check for more than a file can hold, but does not know the size of what a script gives it.
// A count that is too high there becomes one that the check always refuses. See head_fits in spare.rs.
struct HeadRead { uintptr_t fields[5]; }; // what is wrong with it, if anything
extern "C" HeadRead readHead(std::istream *stream, uint32_t *head) {
    auto read = ((decltype(&readHead))(base + 0x4b75764))(stream, head);
    auto given = stream->rdbuf();
    if ((*(uintptr_t **)given)[4] != base + 0x42e78d4) return read; // not Studio's own over given bytes
    auto most = std::max<std::streamsize>(given->in_avail(), 0) * 64;
    for (int i : {4, 5}) if (head[i] > most) head[i] = UINT32_MAX;
    return read;
}
// Studio is about to read a chunk's header. Skip those with nothing outside of the packages.
extern "C" void nextChunk(std::istream *stream) {
    auto reader = readerOf(stream);
    if (!reader || reader->package) return;
    auto &tree = *reader->tree;
    while (reader->next < tree.chunks() && *tree.chunk(reader->next) == 1) ++reader->next;
    if (reader->next < reader->chunks.size()) stream->seekg(reader->chunks[reader->next++]);
}
bool partOf(std::istream *stream, uint32_t *header, Chunk &chunk) {
    auto reader = readerOf(stream);
    if (!reader) return false;
    auto &tree = *reader->tree;
    if (reader->package) {
        chunk = {uintptr_t(tree.bytes + reader->package->model), reader->package->size};
        return true;
    }
    if (reader->next > tree.chunks()) return true;
    auto own = tree.chunk(reader->next - 1);
    if (own[0]) {
        header[1] = 0;
        header[2] = own[1];
        chunk = {uintptr_t(tree.bytes + own[0]), own[1]};
        stream->seekg(0); // Studio adds its place in the file to the address
    }
    return true;
}
// Whether the file is one that was taken apart, and where its chunks begin.
bool findTree(PartReader &reader) {
    auto stream = reader.stream;
    auto &chunks = reader.chunks;
    auto start = stream->tellg();
    std::streamoff largest = 0;
    uint32_t header[4], texts[4]{};
    for (std::streamoff at = start + std::streamoff(32); stream->seekg(at) && stream->read((char *)header, sizeof(header));
         at += sizeof(header) + (header[1] ?: header[2])) {
        chunks.push_back(at);
        if (header[2] > texts[2]) largest = at, std::copy_n(header, 4, texts);
        if (!memcmp(header, "END", 4)) break;
    }
    for (auto &tree : patchTrees()) {
        stream->clear();
        stream->seekg(largest + sizeof(header));
        if (!largest || chunks.size() < tree.chunks() || !packedTexts(stream, texts, tree.stamp())) continue;
        reader.tree = &tree;
        break;
    }
    stream->clear();
    stream->seekg(start);
    return reader.tree;
}
void watchLooks();
// Has Studio read one of its files without what is in the packages. False if all of it is still to be read.
template <class Read> bool readInParts(std::istream *stream, std::vector<Object> *into, const Read &read) {
    static std::atomic<bool> fits{true};
    PartReader reader{stream, nullptr, nullptr, {}};
    if (lacks("markedChunk") || !fits || patchTrees().empty() || !findTree(reader)) return false;
    auto start = stream->tellg();
    {
        PartReading parts(reader);
        read();
    }
    Hanging hanging{*reader.tree, reader.tree->package(0)};
    for (auto &root : *into) hanging.go((char *)root.get());
    if (hanging.whole()) {
        watchLooks();
        return true;
    }
    // Not the tree that was taken apart.
    fits = false;
    fputs("Studio's scripts are not in the order of patch-tree.pack.\n", stderr);
    into->clear();
    stream->clear();
    stream->seekg(start);
    return false;
}
struct Signature { uint64_t type, key; std::string value; uint64_t end; };
struct PatchSums { uint64_t sum[2]; std::vector<Signature> signatures; }; // what Studio checks the file with
static_assert(sizeof(Signature) == 48 && sizeof(PatchSums) == 40, "");
extern "C" void readPatch(void *context, std::istream *stream, std::vector<Object> *into, int a, int b, PatchSums *sums, void *view) {
    auto read = (decltype(&readPatch))(base + 0x4b690f0);
    PatchSums own{};
    if (*(void **)view || !readInParts(stream, into, [&] { read(context, stream, into, a, b, &own, view); }))
        return read(context, stream, into, a, b, sums, view);
    *sums = std::move(own);
}
// The files of plugins. Studio has the sums of its own ones by then, and trusts all their scripts (fillPackage).
struct ToolRead { uintptr_t fields[4]; };
struct Tool { char *top; std::weak_ptr<void> alive; };
[[clang::no_destroy]] std::vector<Tool> tools;
std::atomic<bool> hasTools;
extern "C" ToolRead readTool(void *context, std::istream *stream, std::vector<Object> *into, void *x3, int flags, PatchSums *sums, void *x6, void *info) {
    auto read = (decltype(&readTool))(base + 0x4eb1444);
    ToolRead result;
    PatchSums own{};
    if ((flags & ~0x400) != 3 || !readInParts(stream, into, [&] { result = read(context, stream, into, x3, flags, &own, x6, info); }))
        return read(context, stream, into, x3, flags, sums, x6, info);
    std::lock_guard<std::mutex> hold(partsLock);
    tools.erase(std::remove_if(tools.begin(), tools.end(), [](auto &tool) { return tool.alive.expired(); }), tools.end());
    for (auto &root : *into) tools.push_back({(char *)root.get(), root});
    hasTools = true;
    return result;
}
bool inTool(char *o) {
    if (!hasTools) return false;
    std::lock_guard<std::mutex> hold(partsLock);
    for (; o; o = parentOf(o)) for (auto &tool : tools) if (tool.top == o) return true;
    return false;
}

// Packages that are being read. One place reads one at a time.
struct PackageReading { uintptr_t context; char *package; uintptr_t frame; };
[[clang::no_destroy]] std::vector<PackageReading> packageReadings;
// At the end of Studio's data, for the ways in layout.py: whom to call, how many packages are being read, and
// whom to call when somebody is about to listen to an event.
struct alignas(16) Looks { std::atomic<void *> call; std::atomic<uint64_t> readings; std::atomic<void *> listens; };
Looks *looks() {
    static const auto at = [] {
        unsigned long size = 0;
        auto data = getsegmentdata((const mach_header_64 *)base.start, "__DATA", &size);
        return (Looks *)(data + size) - 1;
    }();
    return at;
}
bool readsPackage() {
    if (!looks()->readings) return false;
    std::lock_guard<std::mutex> hold(partsLock);
    return std::any_of(packageReadings.begin(), packageReadings.end(), [](auto &reading) { return calledFrom(reading.frame); });
}
struct PackageStream : std::streambuf {
    PackageStream(const char *bytes, size_t size) { setg((char *)bytes, (char *)bytes, (char *)bytes + size); }
    pos_type seekoff(off_type by, std::ios_base::seekdir from, std::ios_base::openmode) override {
        auto to = (from == std::ios_base::beg ? eback() : from == std::ios_base::cur ? gptr() : egptr()) + by;
        if (to < eback() || to > egptr()) return pos_type(off_type(-1));
        setg(eback(), to, egptr());
        return to - eback();
    }
    pos_type seekpos(pos_type to, std::ios_base::openmode mode) override { return seekoff(off_type(to), std::ios_base::beg, mode); }
};
void fillPackage(char *o) {
    auto context = *(uintptr_t *)(o + at(0x1891b4, 0x50)) & ~7ul;
    auto frame = (uintptr_t)__builtin_frame_address(0);
    const PatchTree *tree;
    uint32_t part;
    for (;; sched_yield()) {
        std::lock_guard<std::mutex> hold(partsLock);
        bool busy = false, same = false;
        for (auto &reading : packageReadings) {
            if (calledFrom(reading.frame)) return;
            busy |= reading.context == context;
            same |= reading.package == o;
        }
        if ((tree = waitsIn(o))) {
            if (busy) continue;
            part = uint32_t(childList(o) - tree->waiting);
            packageReadings.push_back({context, o, frame});
            ++looks()->readings;
            break;
        }
        if (!same) return;
    }
    // Nothing is held while Studio reads: its task may wait there, and others with it.
    auto &package = tree->package(part);
    PackageStream bytes(tree->bytes + package.model, package.size);
    std::istream stream(&bytes);
    PartReader reader{&stream, tree, &package, {}};
    try {
        PartReading parts(reader);
        const Object none;
        ((void (*)(uintptr_t, std::istream *, char *, void *, void *, int, void *, void *, int, const Object *, void *))
            (base + 0x4b68e18))(context, &stream, o, nullptr, nullptr, 3, nullptr, nullptr, 1, &none, nullptr);
    } catch (...) {
        fputs("Studio could not read a part of its own scripts.\n", stderr);
    }
    Hanging hanging{*tree, package};
    if (!isWaiting(o) && childList(o))
        for (auto child = childList(o)->begin; child != childList(o)->end; ++child) {
            hanging.go((char *)child->get());
            // Studio marks all scripts as its own when it takes the copy, or has read a tool.
            auto own = *child;
            ((void (*)(const Object *, void *))(base + 0x196b7c))(&own, nullptr);
        }
    if (!hanging.whole()) fputs("A part of Studio's own scripts is not what it was.\n", stderr);
    std::lock_guard<std::mutex> hold(partsLock);
    packageReadings.erase(std::find_if(packageReadings.begin(), packageReadings.end(), [&](auto &reading) { return reading.package == o; }));
    --looks()->readings;
}
void fill(char *o) {
    if (isWaiting(o) || looks()->readings) fillPackage(o);
}

// What a script needs to see an instance. Only what Studio hides and tools have packages below them.
uint64_t hiddenBits(char *o) {
    auto kind = *(char **)(o + at(0x2fd4e70, 0x18));
    return *(uint8_t *)(o + at(0x2fd4e84, 0xb5)) | (*(uint64_t *)(kind + at(0x2fd4e78, 0x190)) & 0x78000000000000ff);
}
constexpr uint64_t ROBLOX_ONLY = 8; // what not even a plugin sees
void fillBelow(char *o, bool all, bool tool) {
    if (all && !tool && !hiddenBits(o)) return;
    fill(o);
    auto children = childList(o);
    if (!children) return;
    for (auto child = children->begin; child != children->end; ++child) {
        auto one = (char *)child->get();
        if (tool || (hiddenBits(one) && (all || ((bool (*)(void *))(base + 0x2fd4e5c))(one)))) fillBelow(one, all, tool);
    }
}
// Whether a package that waits has nothing of a class. Studio asks every folder of a place that
// it has opened for the link of what it calls a package.
bool lacksClass(char *o, const std::string &name) {
    auto tree = waitsIn(o);
    if (!tree) return false;
    // Behind the head come the chunks of the classes: a number, and the name with its length.
    for (auto chunk = tree->bytes + tree->package(uint32_t(childList(o) - tree->waiting)).model + 32; memcmp(chunk, "PROP", 4);
         chunk += 16 + *(const uint32_t *)(chunk + 8))
        if (!memcmp(chunk, "INST", 4) && *(const uint32_t *)(chunk + 20) == name.size() && !memcmp(chunk + 24, name.data(), name.size()))
            return false;
    return true;
}
// How far a function looks (LOOKS in layout.py): at the children, at those of a class, at the children for a
// list that began further up, at all below that the running script may see, at all below, and
// at all below for a list that begins there. The third goes without what waits where only Roblox's
// scripts may look: one of them asks for the whole game when a player begins, to find
// microphones, and a package has only folders and modules.
extern "C" void lookInto(char *o, int far, const std::string *name) {
    switch (far) {
    case 0: return fill(o);
    case 1: if (!lacksClass(o, *name)) fill(o); return;
    case 2: if (!(hiddenBits(o) & ROBLOX_ONLY)) fill(o); return;
    case 3: return fillBelow(o, false, inTool(o));
    case 4: return fillBelow(o, true, inTool(o));
    case 5: if (hiddenBits(o) & ROBLOX_ONLY) fillBelow(o, true, false);
    }
}
// Comes from the first instruction of a function, with the instance in x10 and how far in x16.
__attribute__((naked)) void lookFirst() {
    __asm__("stp x29, x30, [sp, #-112]!\nmov x29, sp\nstp x0, x1, [sp, #16]\nstp x2, x3, [sp, #32]\n"
            "stp x4, x5, [sp, #48]\nstp x6, x7, [sp, #64]\nstp x8, x9, [sp, #80]\n"
            "mov x2, x1\nmov x0, x10\nmov w1, w16\nbl _lookInto\n"
            "ldp x0, x1, [sp, #16]\nldp x2, x3, [sp, #32]\nldp x4, x5, [sp, #48]\nldp x6, x7, [sp, #64]\n"
            "ldp x8, x9, [sp, #80]\nldp x29, x30, [sp], #112\nret");
}
void watchLooks() { looks()->call = (void *)lookFirst; }

// What a script waits for has long been there: a package's contents only come late to memory.
extern "C" void tellOfChild(void *signal, const Object *child) {
    if (!readsPackage()) ((decltype(&tellOfChild))(base + 0x341104))(signal, child);
}
// Studio tells Roblox of each model with hashes of scripts, twice. Its file counts as one.
extern "C" void countModel(void *counter) {
    if (!readsPackage()) ((decltype(&countModel))(base + 0x3676b04))(counter);
}

// A server watches seven events of each GUI object for a listener, and six more of each button, so that
// it can ask the players for them. That takes 96 bytes for each, in storage too. As in the Windows build
// (gui_events.rs), an event that nobody has listened to gets one of these empty lists of listeners instead, and
// Studio's own watcher starts when the first listener is about to connect. The lists are told apart
// by the kind of event and by how many words Studio keeps its watcher behind the event.
struct NoListeners {
    std::atomic<int> owners{1};
    int weak = 1;
    void *first = nullptr;
    int group = INT_MAX, mark = 1; // Studio's have 0 for the mark
};
NoListeners noListeners[4][40];
extern "C" void guiListens(uintptr_t *event) {
    auto list = *event - (uintptr_t)noListeners;
    if (list >= sizeof noListeners) return;
    list /= sizeof(NoListeners);
    static const uintptr_t watch[] = {base + 0x637cfd4, base + 0x637d060, base + 0x6398010, base + 0x639809c};
    ((void (*)(uintptr_t *, bool))watch[list / 40])(event + list % 40, false);
}
extern "C" uintptr_t clickWatched, pressWatched, mouseWatched;
extern "C" bool watchesGui(uintptr_t *connection) {
    auto from = (uintptr_t)__builtin_return_address(0);
    auto kind = from == clickWatched ? 0 : from == pressWatched ? 1 : from == mouseWatched ? 2 : 3;
    auto watcher = connection - at(0x637cfec, 0x28) / 8;
    auto event = (uintptr_t *)watcher[at(0x637cff8, 0x20) / 8];
    auto distance = size_t(watcher - event);
    if (distance < 40) {
        auto &none = noListeners[kind][distance];
        if (*event == (uintptr_t)&none) { // guiListens starts the watcher
            *event = 0;
            --none.owners;
        } else if (!*event && !event[-1] && !*connection) { // before the watcher's event lies the one of the scripts
            looks()->listens = (void *)guiListens;
            ++none.owners;
            *event = (uintptr_t)&none;
            return true;
        }
    }
    return ((bool (*)(void *))(base + 0x42e369c))(connection);
}

void destroyText(std::string *text) {
    if (patchText().contains(text->data()) || (text->size() >= 1024 && dropBytes(text->data()))) return;
    ((decltype(&destroyText))(base + 0x1471c))(text);
}

// The hidden script editor sends every test its size limit for large files.
// LanguageService loads the types of the whole API and copies the game's tree
// just to keep that number. Hold it until a script or plugin uses the service.
std::atomic<int64_t> largeFile{1000000}; // Studio's default

void configureServer(char *server, char *settings) {
    auto &given = settings[at(0x65d40cc, 0x14)];
    auto was = given;
    if (was == 1) {
        auto limit = *(const int *)(settings + at(0x65d40d8, 0x10));
        largeFile = limit;
        auto services = providerOf(*(char **)(server + at(0x65d41b0, 0x38)));
        if (!*((void **(*)(void *))(base + 0x226d800))(services)) {
            *(int *)(server + at(0x65d40dc, 0x2c)) = limit;
            given = 0;
        }
    }
    ((decltype(&configureServer))(base + 0x65d4094))(server, settings);
    given = was;
}

void attachLanguage(char *service, void *oldModel, void *model) {
    if (model) *(int64_t *)(service + at(0x663c07c, 0xbc0)) = largeFile;
    ((decltype(&attachLanguage))(base + 0x663cdd4))(service, oldModel, model);
}

// The command bar is a document too, open from the start and never analyzed.
// A flag of Studio picks the old or the new names.
bool commandBarText(const std::string &uri) {
    for (auto name : {"__DefaultCommandBar__", "__CommandLine__",
                      "temporaryScript://DefaultCommandBar", "temporaryScript://CommandLine_"})
        if (!uri.rfind(name, 0)) return true;
    return false;
}

// Studio type-checks every script of an open place and keeps the types. Only
// an analysis callback, an open script or ScriptDiagnosticsService, which is
// behind a flag, can use them. Changes stay in the analyzer's list, and the
// first two ask Studio for another pass. From then on it analyzes as always:
// a pass after each test is also what frees the types.
bool analysisUsed(char *model) {
    if (*(bool *)(base + 0xcf95170)) return true; // StudioScriptDiagnosticsService
    auto service = *((char **(*)(void *))(base + 0xdc0fac))(providerOf(model));
    if (!service) return true;
    // Callbacks by kind, then by name.
    for (auto kind = *(char **)(service + at(0x659cf78, 0x240) + library(0x10)); kind; kind = *(char **)kind)
        if (*(int *)(kind + library(0x10)) == 0x1f && *(size_t *)(kind + library(0x30))) return true;
    auto server = *(char **)(service + at(0x65993b0, 0x128));
    if (!server) return true;
    auto texts = *(char **)(server + at(0x65d4184, 0x60)) + at(0x65fc5f0, 0x160);
    for (auto open = *(char **)(texts + library(0x10)); open; open = *(char **)open)
        if (!commandBarText(*(const std::string *)(open + library(0x10)))) return true;
    return false;
}

void analyzeScripts(char **task) {
    auto analyzer = *task, model = *(char **)(analyzer + at(0x65f4ae8, 0xc8));
    auto &waiting = *(int *)(analyzer + at(0x65f4ad4, 0x1f0));
    bool loaded = model[at(0x65f4aec, 0x638)] & 1 || model[at(0x65f4af4, 0x592)] & 1 || analyzer[at(0x65f4afc, 0x1fa)] == 1;
    static std::atomic<bool> used;
    if (waiting != 1 || !loaded || used || (used = analysisUsed(model)))
        return ((decltype(&analyzeScripts))(base + 0x65f680c))(task);
    waiting = 0;
    // The first pass also sets the place's type solver: the old one if a script
    // is strict by then, else the new one.
    auto workspace = ((char *(*)(void *))(base + 0x49859f0))(model + at(0x65f4830, 0x2f8));
    if (!*(int *)(workspace + at(0x65f4838, 0x584)))
        ((void (*)(void *, int))(base + 0xd0cedc))(workspace + at(0x65f486c, 0x470),
            ((bool (*)(void *))(base + 0x66c44f0))(model) ? 1 : 2);
}

// studioCall makes each script server as Studio does before a place opens.
// Its first script brings the rest of what the constructor would have made.
void openScript(char *server, const char *message) {
    auto &types = *(void **)(server + at(0x65d322c, 0x78) - 8);
    if (types == (void *)(base + 0xd3cb470) && !commandBarText(*(const std::string *)(message + at(0x65d4190, 0x10)))) {
        auto model = *(char **)(server + at(0x65d41b0, 0x38));
        types = ((void *(*)(void *))(base + 0x660f0ec))(model);
        if (!((int (*)(void *))(base + 0x497e820))(model)) { // the edited place
            ((void (*)(void *))(base + 0x65d34d8))(server);
            auto service = ((void *(*)(void *, bool))(base + 0x226d5c0))(providerOf(model), false);
            char allocator;
            *(Object *)(server + at(0x65d4248, 0x108)) = ((Object (*)(void *, void *))(base + 0x65dcb58))(&allocator, service);
        }
    }
    ((decltype(&openScript))(base + 0x65d4118))(server, message);
}

using Factory = Object (*)(const void *);
struct Surface { uintptr_t fields[4]; };
struct Panel { void *model; Surface surface; };
// The simulator owns Studio's settings for Edit, the saved slider and Play.
// Keep all three together while another view borrows the editor's renderer.
struct Levels { int edit, saved, play; };
struct View {
    void **methods;
    void *real = nullptr;
    const void *surface;
    std::atomic<void *> model{nullptr};
    std::weak_ptr<void> bound;
    std::map<std::string, Panel> panels;
    std::vector<uint64_t> captures;
    std::atomic<uint64_t> drawsSince{0};
    std::atomic<uint64_t> capturesUntil{0}; // how long these may wait for what is on view, or zero without any
    std::atomic<uint64_t> size{0}, usual{0}; // the second one stays through a picture of another size
    uint64_t lastSize = 0;
    double physicsCarry = 0, renderCarry = 0;
    uint64_t nextRender = 0;
    void setSize(unsigned w, unsigned h, bool picture = false) {
        size = w | (uint64_t)h << 32;
        if (!picture) usual = size.load();
    }
    void initialSize() {
        unsigned w = 800, h = 600;
        sscanf(getenv("RENIUM_SIZE"), "%ux%u", &w, &h);
        setSize(w, h);
    }
    Levels quality{-1, 0, 0};
    uint64_t checkQuality = 0;
    int lastLevel = 0, assistedSlider = -1;
    // The size of the simulated device's screen, the height above, or zero.
    std::atomic<uint64_t> device{0};
    std::atomic<bool> screenChanged{false};
    bool simulated = false; // its headset
    float scale = 1;
    Object renderer;
    // The Solo server's view, which Studio makes when it first shows the server.
    bool server = false;
    Surface place{};
    uintptr_t options = 0;
    bool eager = false;
    unsigned whole = 0, still = 0;
    uint64_t left = 0, changed = 0;
    // What arrived since the queue was at its shortest, and its longest since then.
    uint64_t least = 0, most = 0, came = 0, since = 0;
    bool endless = false; // the last picture gave up on it
    unsigned pictures = 0, skies = 0, lit = 0, sharpens = 0;
    std::pair<char *, int> lost{}; // see forgetLost
    std::array<uint32_t, 67> sky{};
    void *reflection = nullptr;
    std::atomic<bool> attach{false};
};
// Hold only to publish or copy a view, a binding or pending capture IDs.
std::mutex viewGuard;
std::weak_ptr<View> mainView;
std::shared_ptr<View> currentView() {
    std::lock_guard<std::mutex> hold(viewGuard);
    return mainView.lock();
}
Object binding(View *v) {
    std::lock_guard<std::mutex> hold(viewGuard);
    return v ? v->bound.lock() : nullptr;
}
std::atomic<View *> serverView;
struct DrawnImage { std::weak_ptr<void> image; std::string source; };
using Images = std::unordered_map<char *, DrawnImage>;
Images lastImages[2];
std::mutex imageLock;
void forgetImages(View *v) {
    std::lock_guard<std::mutex> hold(imageLock);
    lastImages[v->server].clear();
}
// The server's renderer borrows the main one's device.
std::atomic<bool> borrowed, mainDraws, released;
std::atomic<bool> backInEdit;
enum : unsigned { Main = 1, Server = 2 };
std::atomic<unsigned> needsDrawing;
// Until then something that a script waits for is being drawn or loaded, for
// which a resting editor has to stay awake.
std::atomic<uint64_t> loading;
void load(bool attach, unsigned view = Main) {
    retainRenderer(5000);
    loading = clock_gettime_nsec_np(CLOCK_MONOTONIC) + NSEC_PER_SEC;
    if (attach) needsDrawing |= view;
}
// Held while a renderer is made or released. A frame never waits for it.
std::mutex renderers;
// When listeners of the shown model last ran, and whether in lightStep. All but
// the model is only touched with that model locked.
struct {
    std::atomic<char *> model;
    char *service; // RunService
    uint64_t last[2]; // PreRender, Heartbeat
    bool alone[2];
} steps;
// A script runs the edited place itself (RunService:Run), or has paused it.
bool editRuns() {
    auto model = steps.model.load();
    return model && model == editModel.load() && *(int *)(steps.service + at(0xbb7170, 0xe0));
}

template<typename... Args> void call(void *p, int method, Args... args) {
    ((void (*)(void *, Args...))(*(void ***)p)[slot(method)])(p, args...);
}

struct PluginFlags {
    std::vector<std::pair<std::string, int>> versions, numbers;
    std::vector<std::pair<std::string, bool>> flags;
    std::vector<std::pair<std::string, std::string>> strings;

    explicit PluginFlags(NSDictionary *settings) {
        NSDictionary *defaults = settings[@"defaults"];
        for (NSString *key in settings[@"versions"])
            versions.emplace_back(key.UTF8String, [settings[@"versions"][key] intValue]);
        for (NSString *key in defaults) {
            id value = defaults[key];
            if ([value isKindOfClass:NSString.class]) strings.emplace_back(key.UTF8String, [value UTF8String]);
            else if (CFGetTypeID((CFTypeRef)value) == CFBooleanGetTypeID()) flags.emplace_back(key.UTF8String, [value boolValue]);
            else numbers.emplace_back(key.UTF8String, [value intValue]);
        }
    }
};

const auto &pluginFlags() {
    static const auto tables = [] {
        @autoreleasepool {
            auto url = [NSBundle.mainBundle URLForResource:@"ReniumPluginFlags" withExtension:@"json"];
            NSData *data = url ? [NSData dataWithContentsOfURL:url] : nil;
            NSDictionary *root = data ? [NSJSONSerialization JSONObjectWithData:data options:0 error:nil] : nil;
            return std::make_pair(PluginFlags(root), PluginFlags(root[@"test"]));
        }
    }();
    return tables;
}

// Models created after watchEdit and those in child processes run the
// smaller set of test plugins. Leave rollout values to Studio.
void prepareModel(void *model) {
    const auto &tables = pluginFlags();
    const bool test = editModel || strcmp(getenv("HOME"), getenv("RENIUM_EDIT_HOME"));
    if (!test) {
        // Studio can check for legacy Lighting before it binds the view.
        // Both services go into a save even if nobody requests a picture.
        for (auto get : {base + 0xd9310, base + 0x4f0d3b4}) // Lighting, LodDataService
            ((void *(*)(void *))get)(providerOf(model));
    }
    const auto &settings = test ? tables.second : tables.first;
    auto apply = [model](const auto &items, auto set) {
        for (const auto &item : items) {
            try {
                set(model, item.first, item.second);
            } catch (...) {} // A retained panel may have registered this setting.
        }
    };
    using Key = const std::string &;
    apply(settings.versions, (void (*)(void *, Key, int))(base + 0x497d130));
    apply(settings.flags, (bool (*)(void *, Key, bool))(base + 0x497bfcc));
    apply(settings.numbers, (int (*)(void *, Key, int))(base + 0x497c60c));
    apply(settings.strings, (std::string (*)(void *, Key, std::string))(base + 0x497caac));
}

extern "C" void needSteps(unsigned ms);
enum class Slider { Update, Borrow, Restore };
void borrowQuality(View *v, Slider action) {
    if (v->server || lacks("borrowQuality")) return;
    auto now = ((Levels (*)())(base + 0x1971c4c))();
    auto &before = v->quality;
    auto apply = (bool (*)(const Levels &, const Levels &, bool))(base + 0x1971c94);
    if (action == Slider::Restore && editModel) {
        if (before.edit != -1) apply(before, now, true);
        before.edit = -1;
        return;
    }
    if (before.edit != -1) return;
    // Let Studio save a script's level even when Edit has gone idle. Writing
    // the slider ahead of it can make it copy that step over the next choice.
    if (editModel && action == Slider::Update) {
        if (v->assistedSlider != now.saved) v->assistedSlider = -1;
        if (std::exchange(v->lastLevel, now.play) != now.play) {
            needSteps(500);
            return;
        }
        if (v->assistedSlider == -1) return;
    }
    if (!editModel || now.play) {
        // Studio rounds 1 and 3 up, then rounds the other odd levels down.
        int slider = now.play < 4 ? (now.play + 1) / 2 : now.play / 2;
        if (now.saved != slider) {
            apply({now.edit, slider, now.play}, now, true);
            now.saved = slider;
        }
    }
    if (v->assistedSlider != -1) v->assistedSlider = now.saved;
    if (action == Slider::Borrow) before = now;
}

void tell(View *v);
void measure(View *v, void *real);
bool mayWrite(void *model) { return !lacks("mayWrite") && ((bool (*)(void *))(base + 0x49772a0))(model); } // whether this thread may
// The place in the editor, not the server or a client of a test.
bool inEditor(void *model) { return !lacks("inEditor") && !((int (*)(void *))(base + 0x497e820))(model); }
void bindModel(View *v, Object dm) {
    if (v->model != dm.get()) {
        forgetImages(v);
        steps.model = nullptr;
        if (v->model && v->model == editModel) borrowQuality(v, Slider::Borrow);
        if (dm && dm.get() == editModel) {
            testCall.pressed = false;
            if (!v->device) borrowQuality(v, Slider::Restore);
            if (unsigned turn = preparedCode) releaseCode(turn);
            endTestRendering();
            // The Stop can come in the middle of a gesture.
            allowTouch(INFINITY);
            backInEdit = true;
        }
        if (dm) {
            // Bind the renderer's services before plugins run, even without a device.
            // GetService alone cannot create the three content providers or ControllerService.
            for (auto get : {base + 0x7e09c, base + 0x7ea60, base + 0x7ee80,   // mesh, solid model, HSR
                             base + 0x35d154, base + 0x5a2fc04, base + 0x5486900}) // controller, text box, video
                ((void *(*)(void *))get)(providerOf(dm.get()));
        }
    }
    {
        std::lock_guard<std::mutex> hold(viewGuard);
        if (v->model != dm.get()) {
            v->captures.clear();
            v->capturesUntil = 0;
            v->endless = false;
        }
        v->model = dm.get();
        v->bound = dm;
    }
    if (v->real) call(v->real, 12, dm);
    // A plugin may run before the first frame, and Studio's view has written its size by then.
    // In a test it comes with the first frame, after Roblox's chat has hidden itself on a small touch
    // screen, and the Solo server never gets one while the player is shown.
    else if (dm && inEditor(dm.get()) && mayWrite(dm.get())) tell(v);
}
void add(View *v, const std::string &name, void *model, const Surface &surface) {
    v->panels[name] = {model, surface};
    if (v->real) call(v->real, 9, &name, model, &surface);
}
void dropPanel(View *v, const std::string &name) {
    v->panels.erase(name);
    if (v->real) call(v->real, 10, &name);
}
// Solo restores its player's docks late and closes all others then, also a panel which a program has opened
// on the server by that time. As in the Windows build (dock_layout).
extern "C" void restoreDocks(void *manager, int model) {
    auto main = currentView();
    for (auto v : {main.get(), serverView.load()}) {
        if (!v || model != 1) continue; // the player's
        auto panel = v->panels.lower_bound("pserv_");
        if (panel != v->panels.end() && !panel->first.compare(0, 6, "pserv_")) return;
    }
    ((decltype(&restoreDocks))(base + 0x867f0b0))(manager, model);
}
void scale(View *v, float n) {
    v->scale = n;
    if (v->real) call(v->real, 31, n);
}
// Keep the full simulation for scripts even if Metal cannot draw it.
void renderDevice(void *real, unsigned w, unsigned h) {
    if (fitsMetal(w, h)) call(real, 37, w, h);
    else releaseRenderer();
}
void device(View *v, unsigned w, unsigned h) {
    if (!v->device && v->model && v->model == editModel) borrowQuality(v, Slider::Borrow);
    // Simulation can stop slider updates. Help only until Studio moves it again.
    v->assistedSlider = v->quality.saved;
    v->device = w | (uint64_t)h << 32;
    measure(v, v->real);
    if (v->real) renderDevice(v->real, w, h);
    // A renderer kept after a picture can be idle too. Its next prepare may be seconds away.
    v->screenChanged = true;
}
void noDevice(View *v) {
    // At actual resolution Studio turns off scaling but leaves the device's size on the widget.
    unsigned w, h;
    if (fixedViewport(v->server, w, h)) return device(v, w, h);
    if (v->device && v->model == editModel) borrowQuality(v, Slider::Restore);
    v->device = 0;
    measure(v, v->real);
    if (v->real) call(v->real, 38);
    v->screenChanged = true;
}
// A renderer that was not told turns VR off with its next frame, as nobody wears a
// headset here.
void simulated(View *v, bool on) {
    v->simulated = on;
    if (v->real) call(v->real, 25, on);
}
bool isSimulated(View *v) { return v->simulated; }
// Without a headset Studio puts the head, the hands and the floor at the origin in every frame.
void headset(View *v) {
    if (lacks("headset") || v->simulated || !v->model) return;
    if (auto service = *((char **(*)(void *))(base + 0x49e824))(providerOf(v->model)))
        ((void (*)(char *))(base + 0x4fa671c))(service);
}
void *model(View *v) { return v->model; }
void *workspace(View *v) {
    auto model = (char *)v->model.load();
    if (!model) return nullptr;
    return ((void *(*)(void *))(base + 0x49859f0))(model + at(0x5479318, 0x2f8));
}
void shown(View *v, bool on) {
    if (v->model) ((void (*)(void *, bool))(base + 0x50eb2ec))(v->model, on);
}
void *stats() { static uint64_t zero[8192]; return zero; }
bool loaded() { return true; }
uintptr_t empty() { return 0; }

// Keep the full arm64 calling convention, including indirect returns, when
// passing through to the real RenderView after it has joined the scheduler.
template<size_t slot> __attribute__((naked)) void forward() {
    __asm__("ldr x0,[x0,#8]\nldr x16,[x0]\nldr x16,[x16,%0]\nbr x16" :: "i"(slot * 8));
}
void **idle();
template<size_t... I> void **drawing(std::index_sequence<I...>) {
    // Both views share this table. Finish it before either view can use it.
    static auto table = [] {
        std::array<void *, METHODS> t{(void *)forward<I>...};
        for (auto n : {2, 9, 10, 12, 19, 25, 26, 31, 33, 37, 38, 69}) t[slot(n)] = idle()[slot(n)];
        return t;
    }();
    return table.data();
}

char *guiService(View *v) {
    return *((char **(*)(void *))(base + 0x1dfb60))(providerOf(v->model));
}
void capture(void *signal, uint64_t *id) {
    ((void (*)(void *, uint64_t *))(base + 0x5be9bc))(signal, id);
}

// Studio owns the Solo server's view until Stop, also while it shows the player.
void *additional(View *, const Surface *surface, uintptr_t options) {
    auto v = new View{idle()};
    v->server = true;
    v->place = *surface;
    v->surface = &v->place;
    v->options = options;
    v->initialSize();
    return serverView = v;
}
void destroy(View *v) {
    // Size queries and device creation borrow Studio's raw server view under
    // their respective locks. Let both finish before deleting it.
    {
        std::lock_guard<std::mutex> device(renderers), size(viewGuard);
        auto current = v;
        serverView.compare_exchange_strong(current, nullptr);
    }
    forgetImages(v);
    delete v;
    borrowed = false;
}

// As in pictures.rs, ask for the original now if Roblox has no converted
// image. Archived images and network failures share code 1. The renderer
// gets the request number but loses the message that tells them apart.
// A slot reused before the retry leaves Studio's two-second wait in place.
static std::array<std::atomic<uint64_t>, 256> unavailable;
extern "C" void pictureAnswer(void *provider, void *key, void *location, void *uri, unsigned number, const char *why, unsigned kind) {
    if (kind == 1) {
        bool known = why && (strstr(why, "is archived") || strstr(why, "does not have permission"));
        unavailable[number % unavailable.size()] = known ? uint64_t(number) + 1 : 0;
    }
    ((decltype(&pictureAnswer))(base + 0x53b47ac))(provider, key, location, uri, number, why, kind);
}
extern "C" void retryPicture(void *manager, char **texture, char *request, const double *until) {
    auto kind = (*texture)[at(0x55f481c, 0x11d)];
    auto number = *(unsigned *)(*texture + at(0x55f4820, 0x1c0));
    bool known = kind == 1 && unavailable[number % unavailable.size()].exchange(0) == uint64_t(number) + 1;
    bool original = *(unsigned *)(request + at(0x55efe28, 0x18)) & (1u << 14);
    double now = 0;
    if (original && (known || (kind >= 2 && kind <= 4))) until = &now;
    ((decltype(&retryPicture))(base + 0x55efdd4))(manager, texture, request, until);
}

// Whoever asks for the same maps shares one job of putting them together, also one that waits for the
// images of a closed place for ever. The list is only for that: a job that can still finish does.
static void endSharing() {
    auto generator = *(char **)((void *(*)())(base + 0x1ccd574))();
    if (!generator) return;
    std::vector<Object> held; // release the jobs after unlocking
    StudioLock lock(*(uintptr_t *)(generator + at(0x449b270, 0x28)));
    auto &jobs = *(std::vector<Object> *)(generator + at(0x449b28c, 0x10));
    held = jobs;
    jobs.clear();
}

// Studio takes an image that is asked for again as one that is only renewed. A label then shows what
// there is and never looks again, and for one that was cancelled before it came that is nothing.
extern "C" void askedAgain(char *shown) {
    auto there = shown[at(0x55f03dc, 0x163) - at(0x55f1be4, 0x10)];
    shown[at(0x560ac84, 0x90)] = (there & 0xf0) == 0xf0 ? 1 : 2;
}

enum { ImageLoads = 1, ImageCancelled = 4, ImageLoaded = 5 };
static char &loadState(char *texture) { return texture[at(0x55f1bb8, 0xa0)]; }
static unsigned &loadNumber(char *texture) { return *(unsigned *)(texture + at(0x55f047c, 0x1c0)); }
template <class See> static void eachTexture(char *textures, See &&see) {
    for (auto node = *(char **)(textures + at(0x55f1bac, 0x228)); node; node = *(char **)node) see((Object *)(node + at(0x55f1bb4, 0x30)));
}

// For each view's textures, the numbers of the maps that its last place was loading. A pack is over once
// its maps are put together, but they wait in a queue until the texture with their number takes them in.
// A view that leaves its place takes the numbers away right after this, and nobody else has them: asked
// for as a file, such a map fails, and its material stays bare.
using MapNumbers = std::unordered_map<char *, unsigned>;
static std::unordered_map<char *, MapNumbers> mapNumbers;
static std::mutex mapNumbersLock;
static MapNumbers takeNumbers(char *textures) {
    std::lock_guard<std::mutex> held(mapNumbersLock);
    MapNumbers numbers;
    numbers.swap(mapNumbers[textures]);
    mapNumbers.erase(textures);
    return numbers;
}
static void keepNumbers(char *textures) {
    auto numbers = takeNumbers(textures);
    eachTexture(textures, [&](Object *image) {
        auto texture = (char *)image->get();
        auto kind = (unsigned char)texture[at(0x55f042c, 0xc8)];
        bool map = kind < 32 && 0x67380u >> kind & 1; // as Studio tells a material's maps from other images
        if (loadState(texture) == ImageLoads && map) numbers[texture] = loadNumber(texture);
        else if (loadState(texture) != ImageCancelled) numbers.erase(texture); // cancelled: by the place before
    });
    if (numbers.empty()) return;
    std::lock_guard<std::mutex> held(mapNumbersLock);
    mapNumbers[textures].swap(numbers);
}

// Loads what was cancelled or dropped, the way Studio starts a pack and asks for a texture again.
struct Wanted { uint64_t words[12]; };
static void loadOn(char *textures) {
    auto askTexture = [](char *texture, auto &&how) {
        auto wanted = ((Wanted (*)(char *))(base + 0x53f7948))(texture);
        how(&wanted);
        ((void (*)(Wanted *))(base + 0x55ecaf0))(&wanted);
    };
    // A map that is on its way finds its texture by the number, which a cancelled one has lost.
    auto wait = [&](char *texture, unsigned number) {
        loadNumber(texture) = number;
        loadState(texture) = ImageLoads;
        askTexture(texture, [=](Wanted *wanted) { ((void (*)(char *, char *, Wanted *))(base + 0x55f0380))(textures, texture, wanted); });
    };
    endSharing();
    for (auto &held : *(std::vector<Object> *)(textures + at(0x55f080c, 0x1948))) {
        auto pack = (char *)held.get();
        auto step = *(char **)(pack + at(0x5602338, 0x320));
        if (*step == 1 || *step == 6) continue; // over
        auto gets = *(char **)(pack + at(0x56027a0, 0x2c8));
        auto kind = *(uintptr_t *)(pack + at(0x560279c, 0x2e0)) & ~uintptr_t(7);
        // The ground of a place, which asks again when it is shown again, or is gone.
        if (kind == base + 0xcc3d200 && ((std::weak_ptr<void> *)gets)->expired()) {
            *step = 6;
            continue;
        }
        // What gets a material's maps has the numbers too.
        auto maps = *(unsigned *)(pack + at(0x5602958, 0x1ac));
        for (int map = 0; map < 4 && kind == base + 0xcc3eb50; ++map) {
            auto shown = *(char **)(gets + at(0x55ee598, 0x140) + map * 16);
            auto texture = shown - at(0x55f1be4, 0x10);
            if (!(maps >> map & 1) || !shown || loadState(texture) != ImageCancelled) continue;
            wait(texture, *(unsigned *)(gets + at(0x5600220, 0x180) + map * 4));
        }
        ((Object *)(pack + at(0x55fb088, 0x2e8)))->reset();
        ((Object *)(pack + at(0x55fb080, 0x2f8)))->reset();
        *(unsigned *)(pack + at(0x56028ec, 0x1b4)) = 0; // tries
        *(double *)(pack + at(0x5602328, 0x318)) = 0; // when to try again
        *step = 2;
        step[at(0x5601be4, 8)] = 0;
        ((void (*)(char *, void *, float))(base + 0x5602884))(pack, *(void **)(textures + at(0x55f16dc, 0x15c0)), 63); // as Studio's own second try
    }
    auto numbers = takeNumbers(textures);
    eachTexture(textures, [&](Object *held) {
        auto texture = (char *)held->get();
        if (loadState(texture) != ImageCancelled) return;
        texture[at(0x53f79b8, 0x165)] &= 0xf; // tries, also for who asks for it later
        auto number = numbers.find(texture);
        if (number != numbers.end()) return wait(texture, number->second);
        if (held->use_count() < 2) return;
        askTexture(texture, [=](Wanted *wanted) {
            double now = 0;
            ((void (*)(char *, Object *, Wanted *, double *))(base + 0x55efdd4))(textures, held, wanted, &now);
        });
        askedAgain(texture + at(0x55f1be4, 0x10));
    });
}

// A view goes over to another place. Studio then cancels the textures that are still loading and drops
// the packs of them that make up one material. The materials outlive the place, so after a test that was
// stopped early the next ones never got these images, and a picture waited for the packs for ever. Here
// the new place goes on with them. As place_shown in spare.rs.
extern "C" void placeShown(char *textures, const Object *place) {
    if (!*place) keepNumbers(textures);
    auto packs = (std::array<uintptr_t, 3> *)(textures + at(0x55f080c, 0x1948));
    auto loading = std::exchange(*packs, {});
    ((decltype(&placeShown))(base + 0x55f1564))(textures, place);
    *packs = loading;
    if (*place) loadOn(textures);
}

// Whether materials are still loading. Studio's own answer to whether all is there leaves those of the ground
// out. As materials_load in spare.rs.
static bool materialsLoad(char *textures) {
    if (lacks("materialsLoad")) return false;
    for (auto &held : *(std::vector<Object> *)(textures + at(0x55f080c, 0x1948))) {
        auto step = **(char **)((char *)held.get() + at(0x5602338, 0x320));
        if (step == 2 || step == 3) return true;
    }
    return false;
}
// Whether an image is still to get finer. Studio's packed materials come coarse first, and the update after a
// frame asks for more of those that were large in it. As images_sharpen in spare.rs.
static bool imagesSharpen(char *textures) {
    if (lacks("imagesSharpen")) return false;
    bool found = false;
    eachTexture(textures, [&](Object *image) {
        auto texture = (char *)image->get();
        if (loadState(texture) == ImageLoaded) found |= ((bool (*)(char *))(base + 0x53f79ac))(texture);
    });
    return found;
}

char *engineOf(void *renderer) { return *(char **)((char *)renderer + at(0x5471c5c, 0x20)); }
// Players have to wait for the initial terrain cache. Give the worker
// a frame at a time for the same chunks, in the same order.
struct ClusterOptions { uint64_t modes; double seconds; };
__attribute__((used)) static Object terrainQueue(const char *, size_t, void *, unsigned, ClusterOptions *) __asm__("_terrainQueue");
static Object terrainQueue(const char *name, size_t length, void *owner, unsigned kind, ClusterOptions *options) {
    if (options->seconds == 0.006) options->seconds = 1.0 / 60;
    return ((decltype(&terrainQueue))(base + 0x3113bdc))(name, length, owner, kind, options);
}

// Here Studio discards the decoded box and keeps just the byte count.
// The retained packet is decoded as usual when applied to the terrain.
extern "C" size_t terrainLength(unsigned *box, const uint8_t *data, size_t length) {
    if (box[0] == 16 && box[1] == 16 && box[2] == 16) {
        size_t pos = 0, left = 16 * 16 * 16;
        while (pos < length) {
            unsigned header = data[pos++];
            if (header & 0x40) ++pos; // occupancy
            size_t count = 1;
            if (header & 0x80) {
                if (pos >= length) break;
                count += data[pos++];
                if (count == 1) ++pos; // water
            }
            if (pos > length || count > left) break;
            left -= count;
            if (!left) return pos;
        }
    }
    return ((decltype(&terrainLength))(base + 0x4ac7718))(box, data, length);
}

// With `eager` below Studio lists and builds terrain that has changed as it
// draws: beside scripts and without the place's lock, from cells that a script
// may just be freeing. Do both at the end of the step before, which holds the
// lock. What changes from then on waits for the next.
static bool buildsAtOnce(char *terrain) {
    return (*(char **)(*(char **)(terrain + at(0x559efa4, 0x128)) + at(0x559efa8, 0xc78)))[at(0x559efac, 0x34)];
}
// The ground takes the images it asked for from a queue, one step with each frame, also when their
// material is already loaded. Studio's own answer to whether all is there leaves them out.
static std::atomic<bool> groundWaits;
static void askGround(char *terrain) {
    if (lacks("askGround")) return;
    auto images = *(char **)(terrain + at(0x557ae6c, 0x2d8));
    if (images && *(unsigned *)(images + at(0x55b9dd8, 0x88))) groundWaits = true;
}
extern "C" void prepareTerrain(char *terrain) {
    ((void (*)(char *))(base + 0x557f2b0))(terrain);
    askGround(terrain);
    auto grid = *(char **)(terrain + at(0x5588bd8, 0x138));
    // One of the newer kind has built it already.
    if (!grid || grid[at(0x5588be0, 0x15)] || !buildsAtOnce(terrain)) return;
    auto eye = *(char **)(*(char **)(terrain + at(0x5588cf0, 0x128)) + at(0x5588cf4, 0xc18)) + at(0x5588cf8, 0x28);
    ((void (*)(char *, char *))(base + 0x5589898))(terrain, eye);
    ((void (*)(char *))(base + 0x559ec94))(terrain);
}
extern "C" void listTerrain(char *terrain, char *eye) {
    if (!buildsAtOnce(terrain)) ((void (*)(char *, char *))(base + 0x5589898))(terrain, eye);
}
extern "C" void buildTerrain(char *terrain) {
    auto list = (uintptr_t *)(terrain + at(0x559ed1c, 0x948)); // empty but for what came before `eager`
    if (list[0] == list[1] || !buildsAtOnce(terrain)) ((void (*)(char *))(base + 0x559ec94))(terrain);
}

// A cold renderer can spread the light grid over hundreds of frames. Have
// Studio finish it before the first picture, then let movies run normally.
char &atOnce(void *renderer) { return (*(char **)(engineOf(renderer) + at(0x5471d28, 0xc78)))[at(0x5471d2c, 0x34)]; }
void prepareCapture(View *v, void *renderer, bool first) {
    if (lacks("prepareCapture") || lacks("buildTerrain") || first == v->eager || (*(uintptr_t **)renderer)[slot(44)] != base + 0x5471c48) return;
    auto &eager = atOnce(renderer);
    if (first && eager) return; // Already on in Studio.
    eager = v->eager = first;
}

// Clouds measure the sunlight every fifth frame. Once Studio has reported a
// complete frame, the next measurement would break the run of three. Ignore
// only that counter during the check and leave the light itself alone.
bool sceneReady(View *v, char *engine, uintptr_t ready) {
    auto check = (bool (*)(void *))ready;
    if (!v->whole || lacks("sceneReady")) return check(v->real);
    auto scene = *(char **)(engine + at(0x54720b0, 0xc18));
    auto clouds = *(char **)(scene + at(0x54720b4, 0x730));
    if (!clouds || !clouds[at(0x52f4018, 0xea)]) return check(v->real);
    auto &pending = *(unsigned *)(clouds + at(0x52f4024, 0xec));
    auto was = std::exchange(pending, 0);
    bool loaded = check(v->real);
    pending = was;
    return loaded;
}

// Studio reuses the room's reflection rays for small camera moves, but
// tests for exactly the eye that sent them. Once they are back, compare
// at the current eye just for this check, as in settled_here on Windows.
bool cameraReady(View *v, char *engine, uintptr_t ready, char *scene, char *map) {
    auto check = [&] { return sceneReady(v, engine, ready); };
    if (lacks("cameraReady")) return check();
    auto rays = *(char **)(map + at(0x534c840, 0xaa8));
    if (!rays || __atomic_load_n((unsigned *)rays, __ATOMIC_ACQUIRE)) return check();
    using Position = std::array<float, 3>;
    auto eye = *(Position *)(scene + at(0x5588cf8, 0x28));
    auto &first = *(Position *)(rays + at(0x534c850, 0x58));
    auto &second = *(Position *)(rays + at(0x534c874, 0x64));
    auto a = std::exchange(first, eye), b = std::exchange(second, eye);
    bool loaded = check();
    first = a;
    second = b;
    return loaded;
}

// A moving part indoors can start the next reflection as soon as Studio
// presents the last one. Count a swap after the files arrived, leaving
// the refresh in place for the next frame and all other checks to Studio.
bool frameReady(View *v, char *engine, uintptr_t ready) {
    if (v->left || lacks("frameReady")) return sceneReady(v, engine, ready);
    auto scene = *(char **)(engine + at(0x5472050, 0xc18));
    auto map = scene ? *(char **)(scene + at(0x5472054, 0x778)) : nullptr;
    if (!map) return sceneReady(v, engine, ready);
    auto check = [&] { return cameraReady(v, engine, ready, scene, map); };
    auto front = *(void **)(map + at(0x534a4e0, 0x360));
    auto back = *(void **)(map + at(0x534a4d4, 0x370));
    auto before = std::exchange(v->reflection, front);
    if (v->still < 2 || !front || !back || before != back || front == back) return check();
    auto &queued = *(uint64_t *)(map + at(0x534a534, 0xa20));
    auto &blend = *(float *)(map + at(0x534a5e8, 0x4c));
    if (queued != 1 || blend != 0 || !map[at(0x534a56c, 0x4b)]) return check();
    queued = 0;
    blend = 1;
    bool loaded = check();
    blend = 0;
    queued = 1;
    return loaded;
}

// With a Sky and an Atmosphere, Studio works out the sky beside the frames and begins anew when the sun
// or the light has changed. While the day goes by it is never done. This is what it still has to do once
// that is only the next sky and the one on view was begun after the picture was asked for. As next_sky on
// Windows.
unsigned *nextSky(View *v, char *engine) {
    auto scene = lacks("nextSky") ? nullptr : *(char **)(engine + at(0x5472050, 0xc18));
    if (!scene || *(unsigned *)(scene + at(0x54b6760, 0x288)) != 1) return nullptr; // without air
    auto sky = *(char **)(scene + at(0x54b677c, 0x728));
    auto &begun = *(decltype(v->sky) *)(sky + at(0x52e8488, 0x11c));
    if (v->sky != begun) {
        v->sky = begun;
        ++v->skies;
    }
    // The light has changed, or a sky is under way. The rest are images still to come.
    auto toDo = (unsigned *)(sky + at(0x54b6780, 8));
    return v->skies > 2 && !(*toDo & ~(8u | 16u)) ? toDo : nullptr;
}

// What moves or shines differently with every frame has the light around it due again right after each
// one. Once Studio took the time for all of it in two frames in a row, only what has changed since the
// last is due. This is what makes it ask for that. As next_light on Windows.
char *nextLight(View *v, char *engine) {
    if (lacks("nextLight") || v->lit < 2) return nullptr;
    auto grid = *(char **)(engine + at(0x5471fec, 0xcf0));
    auto asks = [&] { return (*(uintptr_t **)grid)[at(0x5471ff4, 0x78) / 8]; };
    if (grid && asks() == base + 0x53dfb94) grid = *(char **)(grid + at(0x53dfb94, 0x10)); // it only stands in front
    if (!grid || asks() != base + 0x53daa08) return nullptr;
    // Another thread has some, or it is on its way to the card.
    auto state = grid + at(0x53daa24, 0x18000);
    auto parts = *(char **)(state + at(0x53daacc, 0x120)) + at(0x53daad0, 0x53000);
    auto differ = [](char *a, char *b) { return *(void **)a != *(void **)b; };
    if (__atomic_load_n(state + at(0x53daa28, 0x160), __ATOMIC_ACQUIRE) ||
        differ(state + at(0x53daa7c, 0x170), state + at(0x53daa7c, 0x178)) ||
        differ(parts + at(0x53daad4, 0x478), parts + at(0x53daad8, 0x480)) ||
        differ(parts + at(0x53dab0c, 0x490), parts + at(0x53dab10, 0x498))) return nullptr;
    return grid + at(0x53daa18, 0xb1);
}

// Studio counts the sounds it asks Roblox for among the files on their way. One that it doesn't get it asks
// for again several times a second, for as long as the game plays it, and a picture waited until by chance
// none was asked for. Now it doesn't wait for sounds. Studio's own count stays. As in sound/files.rs.
static std::mutex soundsGuard;
static std::map<char *, uint64_t> soundsAsked; // of each ContentProvider
static uint64_t filesAsked(char *files) { return __atomic_load_n((uint64_t *)(files + at(0x642dc, 0x1c0)), __ATOMIC_ACQUIRE); }
static uint64_t soundsOf(char *files) {
    std::lock_guard<std::mutex> hold(soundsGuard);
    auto found = soundsAsked.find(files);
    return found == soundsAsked.end() ? 0 : found->second;
}
static void soundGone(char *files) {
    std::lock_guard<std::mutex> hold(soundsGuard);
    auto found = soundsAsked.find(files);
    if (found != soundsAsked.end() && !--found->second) soundsAsked.erase(found);
}
// Studio counts a file that it is about to ask for, and makes what takes the answer.
struct FileTaker { void *fields[4]; ~FileTaker() {} }; // returned in x8
__attribute__((used)) static FileTaker countFile(char *, void *, void *, void *, const std::string *, unsigned) __asm__("_countFile");
static FileTaker countFile(char *files, void *then, void *address, void *form, const std::string *kind, unsigned how) {
    auto taker = ((decltype(&countFile))(base + 0x70fe8))(files, then, address, form, kind, how);
    if (*kind == "Audio") {
        std::lock_guard<std::mutex> hold(soundsGuard);
        auto &asked = soundsAsked[files];
        // Some went with an earlier place that was here, and were never answered.
        asked = std::min(asked + 1, filesAsked(files));
        if (!asked) soundsAsked.erase(files);
    }
    return taker;
}
// It asks, unless that fails at once. Then it takes the file off its count itself.
struct FileFailure { int code; void *text[3]; ~FileFailure() {} };
__attribute__((used)) static FileFailure askFile(char *, void **, unsigned, void *, void *, void *, void *, void *) __asm__("_askFile");
static FileFailure askFile(char *files, void **request, unsigned how, void *a, void *b, void *c, void *d, void *e) {
    struct Text { const char *text; size_t size; };
    auto kind = ((Text (*)(void *))(base + 0x39ed860))(*request); // the request goes with the call
    bool sound = how != 2 && kind.size == 5 && !memcmp(kind.text, "Audio", 5);
    auto failure = ((decltype(&askFile))(base + 0x6ac88))(files, request, how, a, b, c, d, e);
    if (sound && failure.code) soundGone(files);
    return failure;
}
void takeFile(char **asked, void *answer) {
    if (*(const std::string *)((char *)asked + at(0x8c4a0, 0x50)) == "Audio") soundGone(*asked);
    ((decltype(&takeFile))(base + 0x8c414))(asked, answer);
}
// How many files are on their way that a picture would show, and whether none of them can come for now.
static uint64_t filesComing(char *files) {
    auto asked = filesAsked(files);
    return asked - std::min(asked, soundsOf(files));
}
extern "C" bool filesThere(char *files) {
    auto coming = filesComing(files);
    return coming <= filesApart(coming);
}

// The textures belong to the renderer, not to a place. One that closes while Roblox still owes it an image
// takes the answer along, and Studio would count that as under way for good: no picture would ever be
// complete again. Each one under way holds the queue, so what is counted while only its owner does is lost.
// As forget_lost in headless.rs. Returns the count.
static std::atomic<int> &forgetLost(View *v, char *textures) {
    auto queue = *(char **)(textures + at(0x55f0848, 0x1600));
    auto &loading = *(std::atomic<int> *)(queue + at(0x55f086c, 0x50));
    std::pair<char *, int> lost{queue, ((std::weak_ptr<char> *)queue)->use_count() == 1 ? loading.load() : 0};
    // A new one is counted a moment before it holds the queue, so only what stays is lost.
    if (lost.second && v->lost == lost) loading -= std::exchange(lost.second, 0);
    v->lost = lost;
    return loading;
}

// While a picture waits, ask Studio after each frame if everything on view is
// loaded. What arrives in one frame can request more in the next, so want
// three in a row. See wait_for in renium-backend/src/headless.rs.
void watchScene(View *v) {
    auto &scene = scenes[v->server];
    auto ready = (*(uintptr_t **)v->real)[slot(44)];
    if ((!loadingCapture() && !v->capturesUntil) || ready != base + 0x5471c48) {
        v->whole = v->changed = v->lit = 0;
        scene = 0;
        if (v->capturesUntil) v->capturesUntil = 1; // nobody can tell
        return;
    }
    auto engine = engineOf(v->real);
    auto files = *(char **)(engine + at(0x5471c60, 0xc90)), meshes = *(char **)(engine + at(0x5471c70, 0xc88));
    if (!files || !meshes) return; // They come with the first frame.
    auto coming = filesComing(files), apart = filesApart(coming);
    uint64_t shapes = *(unsigned *)(meshes + at(0x5471c74, 0xd8));
    auto left = coming - apart + shapes - std::min(shapes, apart); // a mesh waits for its file
    auto time = clock_gettime_nsec_np(CLOCK_MONOTONIC) / NSEC_PER_MSEC;
    // A place that loads gets the queue ever shorter. A game that asks for something new all the time only
    // keeps it going round: as much came as was in it at any moment, several times over.
    if (!v->changed || left < v->least) {
        v->least = v->most = left;
        v->came = 0;
        v->since = time;
    } else {
        v->most = std::max(v->most, left);
        v->came += v->left > left ? v->left - left : 0;
    }
    bool endless = v->came > v->most * 4 && time - v->since >= (v->endless ? 1000 : 20000);
    if (!v->changed || left != v->left) {
        v->left = left;
        v->changed = time;
        v->still = 0;
    }
    ++v->still;
    if (unsigned(picturesAsked) != v->pictures) {
        v->pictures = picturesAsked;
        v->skies = v->sharpens = 0;
    }
    v->lit = !lacks("prepareCapture") && atOnce(v->real) ? v->lit + 1 : 0; // the last frame
    auto sky = nextSky(v, engine);
    auto light = nextLight(v, engine);
    auto toDo = sky ? std::exchange(*sky, 0) : 0;
    auto asks = light ? std::exchange(*light, 0) : 0;
    auto textures = *(char **)(engine + at(0x5471d18, 0xbb8));
    // Studio also counts the images that load, each until its file is there.
    auto &images = forgetLost(v, textures);
    auto without = std::min(images.load(), int(apart));
    images -= without;
    bool ground = groundWaits.exchange(false), loaded = frameReady(v, engine, ready) && !ground && !materialsLoad(textures);
    images += without;
    if (sky) *sky = toDo;
    if (light) *light = asks;
    // The next frames ask for the finer images that this one lacked. Nobody waits longer for one that Studio
    // has no room for.
    v->sharpens = loaded && imagesSharpen(textures) ? v->sharpens + 1 : 0;
    if (v->sharpens && v->sharpens <= 10) loaded = false;
    v->whole = loaded ? v->whole + 1 : 0;
    v->endless = v->whole < 3 && (v->endless || endless);
    bool stalled = time - v->changed >= 60000 || (!left && v->still >= 15), still = v->still >= 15 && time - v->changed > 5000;
    // The line was down before somebody asked for the picture.
    bool away = still && filesWait() >= 60000;
    scene = (v->whole >= 3 ? SceneLoaded : 0) | (still ? SceneStill : SceneChanging) | (left ? ScenePending : 0) |
            (stalled ? SceneStalled : 0) | (away ? SceneAway : 0) | (apart || filesLost() ? SceneLost : 0) | (endless ? SceneEndless : 0);
}

// The first frames of a new renderer lack the sky, textures and characters. As on Windows, a game's
// screenshots wait until all of that is there.
void takeCaptures(View *v) {
    uint64_t until = v->capturesUntil;
    if (!until) return;
    if (v->whole < 3 && clockNow() < until) return load(false);
    std::vector<uint64_t> pending;
    {
        std::lock_guard<std::mutex> hold(viewGuard);
        pending.swap(v->captures);
        v->capturesUntil = 0;
    }
    // A capture callback can itself request a picture.
    if (auto gui = binding(v) ? guiService(v) : nullptr)
        for (auto id : pending) capture(gui + at(0x62efba0, 0x218), &id);
}

// Games can compare the counts for successive frames to choose their lighting.
// Keep Studio's own getters and let the next render step know the game read one.
using SceneCount = unsigned (*)(void *);
static SceneCount counts[2];
static std::atomic<bool> sampled;
template<unsigned N> unsigned readCount(void *stats) {
    sampled = true;
    return counts[N](stats);
}
extern "C" void registerSceneCount(void *property, const char *name, void *category, SceneCount get,
                                   uintptr_t a, uintptr_t b, uintptr_t c, uintptr_t d) {
    bool triangles = !strcmp(name, "SceneTriangleCount");
    counts[triangles] = get;
    ((decltype(&registerSceneCount))(base + 0xc1aacc))(property, name, category, triangles ? readCount<1> : readCount<0>, a, b, c, d);
}

// PreloadAsync hands textures and fonts to the render step. No image
// needs to be on screen (Rojo waits for fonts before creating its UI).
bool preloads(View *v) {
    if (!v->server && sampled.exchange(false) && v->model != editModel) return true;
    // Rather draw for nothing than let a game wait forever. Without stepFonts fonts need it too.
    if (lacks("preloads") || lacks("stepFonts")) return true;
    auto content = *((char **(*)(void *))(base + 0x58cf0))(providerOf(v->model));
    if (!content) return false;
    auto waits = [content](int list) { return *(char **)(content + list) != *(char **)(content + list + 8); };
    return waits(at(0x5475654, 0x258)) || waits(at(0x61970, 0x270));
}

// The service of a video that a script records, or null.
char *recording(View *v) {
    if (lacks("recording")) return nullptr;
    auto video = ((char *(*)(void *))(base + 0x5486900))(providerOf(v->model));
    return video && *(void **)(video + at(0x4560fcc, 0xf8)) ? video : nullptr;
}
// It waits for the renderer's answer. One that was made for it did not hear of it.
void startRecording(View *v) {
    auto video = lacks("startRecording") ? nullptr : recording(v);
    if (!video || !video[at(0x4560f6c, 0x148)]) return;
    struct { uint64_t request; uintptr_t answer[2]; } start;
    start.request = *(uint64_t *)(*(char **)(video + at(0x4560fcc, 0xf8)) + at(0x4560ee4, 0x58)) & 0xffffffffff;
    memcpy(start.answer, video + at(0x4560f50, 0x128), sizeof start.answer);
    ((void (*)(void *, void *))(base + 0x456314c))(video + at(0x4560fa0, 0xd8), &start);
}

char *cameraOf(void *world) { return ((char *(*)(void *))(*(void ***)world)[at(0x5479324, 0x3b0) / 8])(world); }
static void rememberImages(Images &images, char *parent);

// A simultaneous capture either extends this renderer's life or queues for the next one.
bool beginRelease(View *v) {
    std::lock_guard<std::mutex> hold(viewGuard);
    if (!rendererIdle() || (!v->server && borrowed)) return false;
    if (!v->server) mainDraws = false;
    return true;
}

// For a person Studio draws less where frames take long, and stays with that. So does a film;
// one picture has the time for all of it. A level that somebody set by hand counts for both, also
// one that a plugin sets only for the draw, between RenderStepped and PreAnimation.
void pictureLevel(View *v) {
    if (lacks("pictureLevel")) return;
    bool whole = stillCapture();
    if (whole) {
        auto set = ((Levels (*)())(base + 0x1971c4c))();
        whole = !(v->model == editModel ? set.edit : set.play);
    }
    *(int *)(base + 0xcf4f630) = whole ? 21 : 0; // DebugFRMQualityLevelOverride
}

// Attach or release the view's renderer, with the DataModel locked before the
// render step. Without one, only do what the game can notice.
void follow(View *v) {
    auto &scene = scenes[v->server];
    if (v->real) {
        if (v->model && (preloads(v) || recording(v))) load(false);
        watchScene(v);
        if (!v->server) takeCaptures(v);
        std::unique_lock<std::mutex> hold(renderers, std::try_to_lock);
        if (!hold || !beginRelease(v)) {
            if (hold) hold.unlock();
            return prepareCapture(v, v->real, preparingCapture(v->capturesUntil) && !(scene & ScenePending));
        }
        if (v->model) {
            std::lock_guard<std::mutex> lock(imageLock);
            auto &images = lastImages[v->server];
            for (auto it = images.begin(); it != images.end(); )
                if (it->second.image.expired()) it = images.erase(it); else ++it;
            rememberImages(images, providerOf(v->model));
        }
        prepareCapture(v, v->real, false);
        // Disconnect Studio's model callbacks before destroying its device.
        call(v->real, 12, Object{});
        v->methods = idle();
        v->real = nullptr;
        v->renderer.reset();
        if (v->server) borrowed = false;
        else released = true;
    }
    if ((!v->server || mainDraws) && v->attach.exchange(false)) {
        auto p = v->renderer.get();
        v->whole = v->changed = v->lit = 0;
        scene = 0;
        // Binding a place with an ID divides the screen's size by the scale, and Studio can
        // only set that behind it. The infinite size ended Studio in the first picture.
        auto &scale = *(float *)(engineOf(p) + at(0x5633718, 0xd98));
        bool unset = !scale;
        if (unset) scale = v->scale;
        measure(v, p); // told to the place with the binding
        auto bound = binding(v);
        call(p, 12, bound);
        if (unset) scale = 0;
        call(p, 31, v->scale);
        if (uint64_t size = v->device) renderDevice(p, (unsigned)size, (unsigned)(size >> 32));
        call(p, 25, v->simulated);
        prepareCapture(v, p, preparingCapture(v->capturesUntil));
        v->real = p;
        v->drawsSince = clockNow();
        v->methods = drawing(std::make_index_sequence<METHODS>{});
        if (!v->server) {
            std::lock_guard<std::mutex> hold(viewGuard);
            mainDraws = true;
        }
        if (bound) startRecording(v);
        return;
    }
    if (!v->model) return;
    if (preloads(v) || recording(v)) load(true, v->server ? Server : Main);
}

// The millimetres that the player's screen, or the simulated device's, takes up on this one.
// GuiService.ViewportDisplaySize goes by them. Studio measures its widget, which has no say here,
// and never lays out the Solo server's view.
std::array<unsigned, 2> millimetres(View *v) {
    static const double each = [] {
        auto screen = QGuiApplication::primaryScreen();
        return 25.4 / (screen ? screen->physicalDotsPerInch() * screen->devicePixelRatio() : 96);
    }();
    uint64_t size = v->device;
    if (!size) size = v->usual;
    return {(unsigned)lround((unsigned)size * each), (unsigned)lround((size >> 32) * each)};
}
void measure(View *v, void *real) {
    if (v->server || !real) return;
    auto size = millimetres(v);
    call(real, 33, size[0], size[1]);
}
void tellDisplay(View *v, void *gui) {
    if (v->server || lacks("tellDisplay")) return;
    auto size = millimetres(v);
    ((void (*)(void *, unsigned, unsigned))(base + 0x63a6a50))(gui, size[0], size[1]);
}

// Write what scripts read of the view, with the setters of RenderView::renderPrepare.
// The interfaces have their size before the render step, which lays them out. The
// camera gets it behind that step, which still goes by the last frame, the first one
// of a test by 1, 1. So whoever hears of the camera's size reads the right AbsoluteSize.
void *tellInterfaces(View *v) {
    auto gui = workspace(v) ? guiService(v) : nullptr;
    if (!gui) return nullptr;
    uint64_t size = v->device;
    if (!size) size = v->size;
    float rect[] = {0, 0, (float)(unsigned)size, (float)(size >> 32)};
    ((void (*)(void *, float *))(base + 0x63a5a0c))(gui, rect);
    tellDisplay(v, gui);
    return gui;
}
// The GUI step shared by RunService's Heartbeat and RenderStepped. Only the
// rectangle has changed. Lay it out without advancing the clock.
bool layoutScreen(View *v) {
    if (lacks("layoutScreen")) return false;
    auto gui = tellInterfaces(v);
    if (!gui) return false;
    double step[2]{};
    ((void (*)(void *, const double *))(base + 0x63ad268))(gui, step);
    return true;
}
void tellCamera(View *v) {
    auto world = workspace(v);
    if (!world) return;
    auto camera = cameraOf(world);
    if (!camera) return;
    uint64_t size = v->device;
    if (!size) size = v->size;
    ((void (*)(void *, unsigned))(base + 0x50e20e0))(camera, (unsigned)size | (unsigned)(size >> 32) << 16);
    if (auto gui = guiService(v))
        ((void (*)(void *, void *))(base + 0xa0454c))(camera + at(0x546df9c, 0xc0), gui + at(0x546dfa0, 0x330));
    ((void (*)(void *, float))(base + 0x50e206c))(camera, -.1f);
}
void tell(View *v) {
    tellInterfaces(v);
    tellCamera(v);
}

void layout(View *v, unsigned, unsigned) {
    follow(v);
    measure(v, v->real);
}
// A model's lock, as Studio's own windows take it: not again if this thread has it.
struct HoldModel {
    void *locks[2]{};
    explicit HoldModel(void *model) { ((void (*)(HoldModel *, void *))(base + 0x859f378))(this, model); }
    ~HoldModel() { ((void (*)(HoldModel *, void *))(base + 0x50f66c0))(this, nullptr); }
    HoldModel(const HoldModel &) = delete;
};

// Studio never lays out the Solo server's view. It prepares, draws and presents
// it within the main view's frame, after that one is prepared.
void prepare(View *v, void *metric, unsigned from) {
    if (v->server) {
        follow(v);
        // Its next Heartbeat can come after the camera's size notification.
        auto size = v->size.load();
        if (v->real && v->model && std::exchange(v->lastSize, size) != size) layoutScreen(v);
    }
    // The server's model is locked here, the main view's only behind its render step.
    if (!v->real) return v->server && v->model ? tell(v) : void();
    pictureLevel(v);
    // Preparing either view delivers EditableMesh changes to both worlds.
    Object other;
    if (borrowed) {
        std::lock_guard<std::mutex> hold(viewGuard);
        auto main = mainView.lock();
        auto peer = v->server ? main.get() : std::atomic_load(&serverView);
        if (peer && peer->real) other = peer->bound.lock();
    }
    if (other && other.get() != v->model) {
        HoldModel held(other.get());
        return call(v->real, 19, metric, from);
    }
    call(v->real, 19, metric, from);
}

// RenderView ends the MicroProfiler frame here. Without a renderer we still
// have a frame to record. Solo's two views share the main view's frame.
static void finishProfileFrame(View *v) {
    if (!v->server && !lacks("finishProfileFrame")) ((void (*)())(base + 0x30e3048))();
}

void **idle() {
    static auto table = [] {
        std::array<void *, METHODS> t;
        t.fill((void *)empty);
        t[slot(2)] = (void *)additional;
        t[slot(9)] = (void *)add;
        t[slot(10)] = (void *)dropPanel;
        t[slot(12)] = (void *)bindModel;
        t[slot(19)] = (void *)prepare;
        t[slot(20)] = (void *)finishProfileFrame;
        t[slot(22)] = (void *)headset;
        t[slot(25)] = (void *)simulated;
        t[slot(26)] = (void *)isSimulated;
        t[slot(31)] = (void *)scale;
        t[slot(33)] = (void *)layout;
        t[slot(36)] = (void *)shown;
        t[slot(37)] = (void *)device;
        t[slot(38)] = (void *)noDevice;
        t[slot(44)] = (void *)loaded;
        t[slot(47)] = (void *)workspace;
        t[slot(48)] = (void *)stats;
        t[slot(49)] = (void *)model;
        t[slot(69)] = (void *)destroy;
        return t;
    }();
    return table.data();
}
}

// Studio skips the main view in its frames behind an open script, and input waits
// for them. It skips the server's view while Solo shows the player. With a renderer
// that one goes on, for a recording and to give the renderer back.
static std::atomic<char *> mainSurface, serverSurface;
static bool surfaceVisible(char *surface) {
    return (*(uint8_t **)(surface - 8))[9] >> 7 || surface == mainSurface || (surface == serverSurface && borrowed);
}
static void replaceVisible(char *surface) {
    auto slot = *(uintptr_t *)surface + 12 * sizeof(void *);
    // QWidget::isVisible, inlined: ldur x8, [x0, #-8]; ldrb w8, [x8, #9]; lsr w0, w8, #7; ret
    static constexpr uint32_t visible[] = {0xf85f8008, 0x39402508, 0x53077d00, 0xd65f03c0};
    auto method = *(uintptr_t *)slot;
    if (!memcmp((void *)method, visible, sizeof(visible))) replaceAt(slot, method, (uintptr_t)surfaceVisible);
}
void keepDrawn(void *widget) {
    // Its surface is a part of it, as the main view's, whose class it has.
    char *main = mainSurface, *part = (char *)widget;
    for (int i = 0; main && i < 32; i++, part += sizeof(void *))
        if (*(void **)part == *(void **)main) {
            serverSurface = part;
            return replaceVisible(part);
        }
}

// The size of a picture of the game, where zero was not asked for. The screen
// of a device keeps its shape and is not blown up.
bool pictureSize(bool server, unsigned &w, unsigned &h) {
    auto main = currentView();
    std::lock_guard<std::mutex> hold(viewGuard);
    auto v = server ? serverView.load() : main.get();
    uint64_t size = v ? v->device.load() : 0;
    if (!size) return true;
    if (!fitsMetal((unsigned)size, size >> 32)) return false;
    float width = (unsigned)size, height = size >> 32;
    float fit = std::min({1.f, w ? w / width : 1, h ? h / height : 1});
    w = std::max(1.f, roundf(width * fit));
    h = std::max(1.f, roundf(height * fit));
    return true;
}

void rememberSize(bool server, unsigned w, unsigned h, bool picture) {
    auto main = currentView();
    std::lock_guard<std::mutex> hold(viewGuard);
    if (auto v = server ? serverView.load() : main.get()) v->setSize(w, h, picture);
}

// How many frames a resize still needs. In the main view we can finish it
// here, with the same model lock as in lightStep, before answering the host.
unsigned restoreFrames(bool server) {
    if (lacks("layoutScreen")) return 2;
    if (server) return 1;
    auto v = currentView();
    auto dm = binding(v.get());
    if (!dm || v->device) return 2;
    HoldModel held(dm.get());
    if (v->model != dm.get() || !layoutScreen(v.get())) return 2;
    v->lastSize = v->size;
    tellCamera(v.get());
    return 0;
}

// Create the device on the Qt main thread. Plugin docks may have opened
// before the device existed, so register their extra surfaces as well.
bool enableRenderer(bool server) {
    auto main = currentView();
    if (!main) return true;
    uint64_t usual = main->usual;
    if (!fitsMetal((unsigned)usual, usual >> 32)) return false;
    std::lock_guard<std::mutex> hold(renderers);
    for (auto v : {main.get(), server ? serverView.load() : nullptr}) {
        if (!v || v->renderer) continue;
        if (v->server) {
            auto device = main->renderer.get();
            auto create = (void *(*)(void *, const void *, uintptr_t))(*(void ***)device)[slot(2)];
            if (auto p = create(device, v->surface, v->options))
                v->renderer = Object(p, [](void *p) { call(p, 69); });
            borrowed = bool(v->renderer);
        } else v->renderer = ((Factory)(base + 0x8597444))(v->surface);
        if (!v->renderer) return false;
        for (const auto &panel : v->panels)
            call(v->renderer.get(), 9, &panel.first, panel.second.model, &panel.second.surface);
        v->attach = true;
    }
    return true;
}

// A script can ask on a worker between the driver's click and the first step of Run or Solo.
// Take the turn under the same lock as askTest, and leave it when Studio returns to Edit.
bool testTaken(bool press) {
    std::lock_guard<std::mutex> hold(childrenGuard);
    if (testCall.begins || (testCall.service && hasTest(testCall.service))) return true;
    if (press) testCall.pressed = true;
    return false;
}

// Studio is about to end. A renderer that is still there would go when Studio's
// scheduler is gone already, which crashed once in a hundred times.
bool renderersGone() {
    releaseRenderer();
    auto main = currentView();
    std::lock_guard<std::mutex> hold(renderers);
    auto server = serverView.load();
    return !(main && main->renderer) && !(server && server->renderer);
}

// Nobody asks before a game ends its own test. A player's process still draws as it
// quits, so its event loop can go on until the renderer is given up.
void quit() __asm__("__ZN16QCoreApplication4quitEv");
static bool quitting;
extern "C" void quitStudio() {
    auto time = clock_gettime_nsec_np(CLOCK_MONOTONIC);
    static auto until = time + NSEC_PER_SEC / 4;
    if ((quitting = renderersGone() || time > until)) return quit();
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{ quitStudio(); });
}
__attribute__((used, section("__DATA,__interpose")))
static const struct { void *use, *orig; } quitAdapter = {(void *)quitStudio, (void *)quit};

// A task on Studio's main thread. The person's other Studios tell this one of every plugin
// setting they save. When it quits it can read that and end its store of settings before the
// task for it runs, which crashed then.
extern "C" void runTask(void *task, void (*run)(void *)) {
    if (!quitting || (uintptr_t)run != base + 0x27e01d8) run(task);
}

// A 20 MB plugin script takes six seconds to compile on opening a place and in both
// copies of every test. Keep slow compilations beside this Studio's library. See kept.rs.
static constexpr char hexDigits[] = "0123456789abcdef";
static Digest digest(std::string_view first, std::string_view second = {}) {
    CC_SHA256_CTX hash;
    Digest sum;
    CC_SHA256_Init(&hash);
    for (auto part : {first, second}) CC_SHA256_Update(&hash, part.data(), (CC_LONG)part.size());
    CC_SHA256_Final((unsigned char *)sum.data(), &hash);
    return sum;
}
static bool readScript(const std::string &path, std::string &code) {
    int file = open(path.c_str(), O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC);
    if (file < 0) return false;
    struct stat info;
    Digest sum;
    bool whole = !fstat(file, &info) && S_ISREG(info.st_mode) &&
                 info.st_size > (off_t)sizeof sum && info.st_size <= INT_MAX;
    if (whole) {
        code.resize(info.st_size - sizeof sum);
        whole = read(file, &code[0], code.size()) == (ssize_t)code.size() &&
                read(file, sum.data(), sizeof sum) == sizeof sum && sum == digest(code);
    }
    if (whole) futimes(file, nullptr); // used now
    close(file);
    return whole;
}
static void writeScript(const std::string &folder, const std::string &path, const std::string &code) {
    mkdir(folder.c_str(), 0700);
    auto part = path + "." + std::to_string(getpid());
    int file = open(part.c_str(), O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC, 0600);
    if (file < 0) return;
    auto sum = digest(code);
    bool whole = write(file, code.data(), code.size()) == (ssize_t)code.size() &&
                 write(file, sum.data(), sizeof sum) == sizeof sum;
    close(file);
    if (!whole || rename(part.c_str(), path.c_str())) unlink(part.c_str());
    // Keep the 16 most recently used scripts. Leave other writers' partial files alone.
    std::vector<std::pair<time_t, std::string>> files;
    if (auto all = opendir(folder.c_str())) {
        while (auto entry = readdir(all)) {
            std::string_view name = entry->d_name;
            if (name.size() != 2 * sizeof sum || name.find_first_not_of(hexDigits) != name.npos) continue;
            struct stat info;
            auto old = folder + "/" + entry->d_name;
            if (!lstat(old.c_str(), &info) && S_ISREG(info.st_mode)) files.emplace_back(info.st_mtime, old);
        }
        closedir(all);
    }
    std::sort(files.rbegin(), files.rend());
    for (size_t i = 16; i < files.size(); i++) unlink(files[i].second.c_str());
}
static std::string compiled(const std::string &text, const uintptr_t *options, const uint16_t *parse, void *encoder) {
    auto compile = (std::string (*)(const std::string &, const uintptr_t *, const uint16_t *, void *))(base + 0x35d7e44);
    unsigned warm = text.size() >= 4096 && text.size() < 1 << 20 ? preparedCode.load() : 0;
    if (!warm && text.size() < 1 << 18) return compile(text, options, parse, encoder);
    // The first four ints include the optimization and debug levels. As a pair they can
    // look like a pointer. Only the pointers move with Studio's image between launches.
    std::array<uintptr_t, 14> how{options[0], options[1]};
    for (int i = 2; i < 12; i++) how[i] = options[i] ? options[i] - base.start : 0;
    how[5] = (uint32_t)options[5]; // the other half is padding
    how[12] = *parse;
    how[13] = encoder ? (uintptr_t)encoder - base.start : 0;
    auto sum = digest({(const char *)how.data(), sizeof how}, text);
    if (warm) {
        {
            std::lock_guard<std::mutex> hold(codeLock);
            auto found = readyCode.find(sum);
            if (found != readyCode.end()) return found->second;
        }
        if (expectedPatch) {
            auto code = compile(text, options, parse, encoder);
            std::lock_guard<std::mutex> hold(codeLock);
            if (preparedCode == warm) readyCode.emplace(sum, code);
            return code;
        }
        if (text.size() < 1 << 18) return compile(text, options, parse, encoder);
    }
    Dl_info ours;
    if (!dladdr((void *)writeScript, &ours)) return compile(text, options, parse, encoder);
    std::string folder = ours.dli_fname, code;
    folder.replace(folder.rfind('/') + 1, std::string::npos, "compiled");
    auto path = folder + "/";
    for (unsigned char byte : sum) path += hexDigits[byte >> 4], path += hexDigits[byte & 15];
    static std::mutex turn; // both copies of a test want the same
    std::lock_guard<std::mutex> lock(turn);
    if (readScript(path, code)) return code;
    auto start = clock_gettime_nsec_np(CLOCK_MONOTONIC);
    code = compile(text, options, parse, encoder);
    if (clock_gettime_nsec_np(CLOCK_MONOTONIC) - start > NSEC_PER_SEC / 4) writeScript(folder, path, code);
    return code;
}
// Studio only prints what is wrong with a command that isn't Luau. In a test, where no loadstring tells
// it first, whoever sent one waited for the whole of its time. The command (evaluate_code in mac.rs)
// then runs with an error that says it in place of the code.
__attribute__((used)) static std::string compileScript(const std::string &, const uintptr_t *, const uint16_t *, void *)
    __asm__("_compileScript");
static std::string compileScript(const std::string &text, const uintptr_t *options, const uint16_t *parse, void *encoder) {
    auto code = compiled(text, options, parse, encoder);
    static const std::string head = "--[[Renium]] local function user(...) ";
    if (code.empty() || code[0] || text.compare(0, head.size(), head)) return code;
    auto end = text.rfind("\nend\nlocal reply = ");
    if (end == text.npos) return code;
    // Without what stands around it the code gets the words that it gets in Edit.
    auto alone = compiled(text.substr(head.size(), end - head.size()), options, parse, encoder);
    auto told = "CommandBar" + (alone.empty() || alone[0] ? code : alone).substr(1), said = head + "error(\"";
    for (unsigned char byte : told) {
        char number[5];
        snprintf(number, sizeof number, "\\%03d", byte);
        said += number;
    }
    return compiled(said + "\", 0)" + text.substr(end), options, parse, encoder);
}

// Luau already looks up a path such as WHEEL.Position while it loads a command, if an earlier one
// has left an object as WHEEL. The object makes that command Studio's current script, and only the
// end of a script's run puts the last one back. Studio would still ask it for its script after a
// stopped test has taken it along.
extern "C" int loadBytecode(void *thread, const char *name, const char *code, size_t size, int globals) {
    struct Kept {
        uintptr_t &now, was = now;
        ~Kept() { now = was; }
    };
    auto context = ((char *(*)())(base + 0x2f65f2c))();
    Kept script{*(uintptr_t *)(context + at(0x47badd4, 0x18))};
    Kept rights{*(uintptr_t *)(context + at(0x47badd0, 0x28))};
    Kept unread{*(uintptr_t *)(context + at(0x47badd0, 0x30))};
    return ((decltype(&loadBytecode))(base + 0x361cee8))(thread, name, code, size, globals);
}

// While a place opens, Studio has a plugin show a dialog, which loads React and 1,300 modules more
// that stay until exit. Nobody sees it here. As in the Windows build, this stands in for the module
// that waits for the dialog, and gives its manager the same answers. A text without bytecode is compiled.
struct SharedText { uint64_t hash[2]; uint32_t kind; std::string text; };
[[clang::no_destroy]] static const SharedText openDialog{{}, 0, R"(return function(manager)
    manager.ShowDialog:Connect(function()
        task.spawn(function() manager:OnDialogShownAsync() end)
    end)
    manager:OnPluginInitializedAsync()
end)"}, noBytecode{};
static void countLoad(const char *thread);

// Studio reads its settings from one text of 1.7 MB as it starts and keeps that until exit. As in the Windows
// build (pools.rs), it goes once it is read. The first engine asks Roblox for it, any other beside it finds it in
// the memory they share.
static void dropSettings(char *settings) {
    auto &text = *(std::shared_ptr<char> *)(settings + at(0x2568cb8, 0x30));
    if (text.use_count() != 1) return;
    auto kept = (std::string *)(text.get() + 8); // behind its methods
    if (kept->size() < 65536 || kept->size() > kept->capacity()) return;
    struct { uintptr_t words[3]; } own{};
    std::swap(own, *(decltype(own) *)kept); // all zeros are an empty string
    ((void (*)(void *))(base + 0x1471c))(&own);
}
extern "C" void readSettings(char *manager, void *apply, void *form) {
    ((decltype(&readSettings))(base + 0x2568410))(manager, apply, form);
    dropSettings(manager + at(0x2568a64, 0x40));
}
extern "C" bool fetchedSettings(char *settings) {
    bool good = ((decltype(&fetchedSettings))(base + 0x8376030))(settings);
    dropSettings(settings);
    return good;
}
extern "C" int loadModule(void *thread, const SharedText *const *source, const char *name, int globals, int flags) {
    static const SharedText *const dialog[]{&openDialog, &noBytecode};
    if (!strncmp(name, "=CorePackages.", 14) || !strncmp(name, "=CoreGui.", 9)) countLoad((char *)thread);
    if (!strcmp(name, "=sabuiltin_CancellableDialog.rbxm.__RBX_PreInit.__RBX_PreInit_Standalone.recordDialogRequest"))
        source = dialog;
    return ((decltype(&loadModule))(base + 0x47493d4))(thread, source, name, globals, flags);
}

// Saving a place as text. Studio makes an element for every object, property and value first
// and then writes them all, each character with a guard around it. It writes an object as soon
// as its element is there now, and lets go of what it wrote. See place_text.rs.
struct Streambuf : std::streambuf {
    static char *next(std::streambuf &b) { return (b.*&Streambuf::pptr)(); }
    static size_t room(std::streambuf &b) { return (b.*&Streambuf::epptr)() - next(b); }
    static void took(std::streambuf &b, size_t n) { (b.*&Streambuf::pbump)((int)n); }
    static std::string_view text(std::streambuf &b) {
        auto first = (b.*&Streambuf::pbase)();
        return {first, size_t(next(b) - first)};
    }
};
// `out << text`, which is all of it if there is room, no width to fill and nobody to flush.
extern "C" void *putText(std::ostream &out, const char *text, size_t size) {
    auto buffer = out.rdbuf();
    if (!buffer || !out.good() || out.tie() || out.width() || out.flags() & std::ios::unitbuf ||
        Streambuf::room(*buffer) < size || size > INT_MAX)
        return &(out << std::string_view(text, size));
    memcpy(Streambuf::next(*buffer), text, size);
    Streambuf::took(*buffer, size);
    return &out;
}

struct Element {
    Element *next, *first, *last;
    // Delete the elements in this one, whether there were any.
    bool empty() {
        auto e = first;
        bool any = e;
        first = last = nullptr;
        while (e) {
            auto after = e->next;
            ((void (*)(Element *))(base + 0x18765a8))(e);
            ((void (*)(Element *))(base + 0x42d769c))(e);
            e = after;
        }
        return any;
    }
};
struct PlaceWriter {
    char *writer;
    void line() const { putText(**(std::ostream **)(writer + at(0x4bb17a4, 0x48)), "\n", 1); }
    void open(Element *e, int depth) const { ((void (*)(char *, Element *, int))(base + 0x4bb2af8))(writer, e, depth); }
    void close(Element *e, int depth) const { ((void (*)(char *, Element *, int))(base + 0x4bb175c))(writer, e, depth); }
    // Write the elements in this one, whether there are any.
    bool inner(Element *element, int depth) const {
        for (auto e = element->first; e; e = e->next) {
            line();
            ((void (*)(char *, Element *, int, void *))(base + 0x4bb2a34))(writer, e, depth + 1, nullptr);
        }
        return element->first;
    }
};
struct Tree {
    void *place;
    Element *root;
    int kind;
    void *shared, *links;
    int flags;
    void make() const {
        ((void (*)(void *, Element *, int, void *, void *, int))(base + 0x4baf4a0))(place, root, kind, shared, links, flags);
    }
};
// Trees that Studio asked for and has not written yet, and the places that are being written:
// Studio's `links`, one for each, by whom, and the depth of the element that gets its children
// now. Not kept by thread: where a task of Studio's waits for a lock, it can go on on another.
struct Placing { void *links; char *writer; int depth; };
static std::mutex placesGuard;
static std::vector<Tree> asked;
static std::vector<Placing *> placing;

extern "C" void askTree(void *place, Element *root, int kind, void *shared, void *links, int flags) {
    Tree tree{place, root, kind, shared, links, flags};
    bool whole = ((bool (*)())(base + 0x2f726e4))(); // Studio's other way to save needs it so
    {
        std::lock_guard<std::mutex> hold(placesGuard);
        asked.erase(std::remove_if(asked.begin(), asked.end(), [&](auto &a) { return a.root == root; }), asked.end());
        if (!whole) asked.push_back(tree);
    }
    if (whole) tree.make();
}
// Studio's own steps for the root, with the elements made in between.
extern "C" void writeTree(char *writer, Element *root, void *shared, void *links) {
    Tree tree{};
    {
        std::lock_guard<std::mutex> hold(placesGuard);
        auto at = std::find_if(asked.begin(), asked.end(), [&](auto &a) { return a.root == root; });
        if (at != asked.end()) {
            tree = *at;
            asked.erase(at);
        }
    }
    if (!tree.root)
        return ((void (*)(char *, Element *, void *, void *))(base + 0x4bb2618))(writer, root, shared, links);
    PlaceWriter to{writer};
    to.open(root, 0);
    to.inner(root, 0);
    {
        // Taken out again also when Studio gives up with an exception.
        struct Entry : Placing {
            Entry(void *links, char *writer) : Placing{links, writer, 0} {
                std::lock_guard<std::mutex> hold(placesGuard);
                placing.push_back(this);
            }
            ~Entry() {
                std::lock_guard<std::mutex> hold(placesGuard);
                placing.erase(std::find(placing.begin(), placing.end(), this));
            }
        } entry(tree.links, writer);
        tree.make();
    }
    if (root->first) to.line();
    if (shared) ((void (*)(char *, void *))(base + 0x4bb2ca4))(writer, shared);
    to.close(root, 0);
}
// An object's element has everything but the objects in it: write it, then them.
extern "C" void makeChildren(void *object, Element *element, void *filter, int kind, void *shared, void *links, int flags) {
    auto make = [&] {
        ((void (*)(void *, Element *, void *, int, void *, void *, int))(base + 0x4baf3d8))(
            object, element, filter, kind, shared, links, flags);
    };
    Placing *in = nullptr;
    {
        std::lock_guard<std::mutex> hold(placesGuard);
        for (auto p : placing) if (p->links == links) in = p;
    }
    if (!in) return make();
    PlaceWriter to{in->writer};
    int depth = ++in->depth;
    to.line();
    to.open(element, depth);
    bool any = to.inner(element, depth);
    element->empty();
    make();
    in->depth--;
    any |= element->empty();
    if (any) to.line();
    to.close(element, any ? depth : 0);
}

// Write a file, and read it to see that it has the text.
bool keepText(const char *path, std::string_view text, bool read) {
    int file = ::open(path, O_WRONLY | O_CREAT | O_TRUNC, 0666);
    if (file < 0) return false;
    auto left = text;
    while (!left.empty()) {
        auto n = ::write(file, left.data(), std::min<size_t>(left.size(), 1 << 30));
        if (n > 0) left.remove_prefix(n);
        else if (!n || errno != EINTR) break;
    }
    if (::close(file) || !left.empty()) return false;
    if (!read) return true;
    if ((file = ::open(path, O_RDONLY)) < 0) return false;
    std::vector<char> block(1 << 20);
    ssize_t n;
    while ((n = ::read(file, block.data(), block.size())) > 0 && (size_t)n <= text.size() &&
           !memcmp(block.data(), text.data(), n)) text.remove_prefix(n);
    ::close(file);
    return !n && text.empty();
}
// What Studio says of a file, if anything is wrong. Made in place, so never moved.
struct Fault {
    alignas(8) char text[sizeof(std::string)];
    bool any = false;
    Fault() {}
    Fault(Fault &&);
    ~Fault() {}
};
// Whatever goes wrong, Studio does it all once more and says what it is.
Fault checkText(const char *how, std::stringstream *stream) {
    @autoreleasepool {
        auto path = string(*(const Array *)how).UTF8String;
        if (path && keepText(path, Streambuf::text(*stream->rdbuf()), how[8])) return Fault();
    }
    return ((Fault (*)(const char *, std::stringstream *))(base + 0x18739bc))(how, stream);
}

// The command bar's own undo list kept the text of every request. Studio
// empties the list when undo is switched off.
void forgetCommands(void *commandBar) {
    if (lacks("forgetCommands")) return;
    auto undo = (void (*)(void *, bool))(base + 0x81eb66c);
    undo(commandBar, false);
    undo(commandBar, true);
}

// A step of a test's start waits for Studio's UI. A stop or a closing place ends that
// wait with an exception, which may not leave the step, and Studio crashed. Whoever has
// the UI already doesn't wait, and out here Studio takes the exception.
struct StudioUi {
    alignas(8) char data[256]; // it takes 40
    StudioUi() { ((void (*)(void *))(base + 0x7438b84))(data); }
    ~StudioUi() { ((void (*)(void *))(base + 0x7438d70))(data); }
};
struct Step { Step(Step &&); ~Step(); }; // made in place, so never moved
static Step startTeleports(void *task, void *place) {
    StudioUi ui;
    return ((Step (*)(void *, void *))(base + 0x2368510))(task, place);
}

// Studio looks whether an object would come into itself before it tells anybody of the move. A script that
// hears of it could put the new parent into the object then: a circle, through which Studio walked up for
// good. What is on its way counts as there already. As in the Windows build (spare.rs).
struct Moving {
    char *object, *to;
    bool operator==(const Moving &m) const { return object == m.object && to == m.to; }
};
// The server and the player of a Solo test move things at the same time, and hold these for an instant.
struct ShortLock {
    os_unfair_lock one = OS_UNFAIR_LOCK_INIT;
    void lock() {
        for (int i = 0; i < 100; ++i) {
            if (os_unfair_lock_trylock(&one)) return;
            __builtin_arm_yield();
        }
        os_unfair_lock_lock(&one);
    }
    void unlock() { os_unfair_lock_unlock(&one); }
};
static ShortLock movingGuard;
static std::vector<Moving> moving;
extern "C" uintptr_t setParent(char *object, char *to, uintptr_t a, uintptr_t b, uintptr_t c, uintptr_t d) {
    struct Move {
        Moving own;
        explicit Move(Moving m) : own(m) {
            std::lock_guard<ShortLock> hold(movingGuard);
            moving.push_back(own);
        }
        ~Move() {
            std::lock_guard<ShortLock> hold(movingGuard);
            moving.erase(std::find(moving.rbegin(), moving.rend(), own).base() - 1);
        }
    } move({object, to});
    return ((decltype(&setParent))(base + 0x2fd646c))(object, to, a, b, c, d);
}
// How many objects may lie in one another: Studio goes through them by calls in calls until its stack is full.
// As in the Windows build.
constexpr size_t deepest = 2000;
static void raise(const char *why) { ((void (*)(const char *))(base + 0x42deba8))(why); }
static bool tooDeep(char *object, char *to) {
    size_t above = 1;
    for (; to; to = parentOf(to)) ++above;
    // The children that are still to be looked at, on each level of the way down.
    std::vector<std::pair<Object *, Object *>> ways;
    for (;;) {
        auto list = childList(object);
        if (list && list->begin != list->end) ways.push_back({list->begin, list->end});
        if (above + ways.size() > deepest) return true;
        while (!ways.empty() && ways.back().first == ways.back().second) ways.pop_back();
        if (ways.empty()) return false;
        object = (char *)ways.back().first++->get();
    }
}
// For what is read by calls in calls.
struct Level {
    size_t &level;
    Level(size_t &now, size_t most, const char *why) : level(now) {
        if (level >= most) raise(why);
        ++level;
    }
    ~Level() { --level; }
};
static constexpr char fileTooDeep[] = "The file has too many objects inside one another";
// The first look at a file that is text goes into its objects in the same way as the reading of them below.
extern "C" void checkObjects(void *element, void *all) {
    static thread_local size_t level;
    Level here(level, deepest, fileTooDeep);
    ((decltype(&checkObjects))(base + 0x4b99e74))(element, all);
}
// What is in an object of a file that is text gets its parent only when all of it has been read.
extern "C" void readObjects(char *into, void *element, void *links, uintptr_t kind) {
    static thread_local size_t level;
    Level here(level, deepest, fileTooDeep);
    ((decltype(&readObjects))(base + 0x4b9be14))(into, element, links, kind);
}
// The selectors in one pair of brackets, which are read by calls in calls.
extern "C" unsigned readSelectors(void *into, const char **text, bool inside) {
    static thread_local size_t level;
    Level here(level, 800, "Selector error: more than 800 selectors inside one another");
    return ((decltype(&readSelectors))(base + 0x49ec518))(into, text, inside);
}
extern "C" void checkParent(char *object, void *from, char *to, int some, int locked) {
    std::vector<Moving> others;
    {
        std::lock_guard<ShortLock> hold(movingGuard);
        if (moving.size() > 1) others = moving;
    }
    std::vector<char *> above;
    if (!others.empty() && to != object) above.push_back(to);
    while (!above.empty()) {
        auto here = above.back();
        above.pop_back();
        for (; here && here != object; here = parentOf(here))
            for (auto &m : others)
                // Studio marks an object while it moves, and gives it the new parent halfway.
                if (m.object == here && m.to && m.to != parentOf(here) && here[at(0x2fd6500, 0xb4)] & 2) {
                    above.push_back(m.to);
                    m.object = nullptr;
                }
        if (!here) continue;
        auto name = [](char *o) { return (*(std::string (***)(char *))o)[at(0x2fd6da4, 0xb8) / 8](o); };
        ((void (*)(const char *, const std::string &, const std::string &))(base + 0x2fe0ba4))(
            "Attempt to set parent of {} to {} would result in circular reference", name(object), name(to));
    }
    ((decltype(&checkParent))(base + 0x2fd6d6c))(object, from, to, some, locked);
    if (to && tooDeep(object, to)) raise("Attempt to set parent would put more than 2000 objects inside one another");
}

// What follows is as in the Windows build, too, down to `placeNode`.
//
// Before an object leaves something, Studio tells each one that it was in of the object and of all that is
// in it, and when it has come into something else, each of those. The scripts that hear of it can move all
// of them about meanwhile. In Studio, one that a script takes out before it is told of the rest hears of it
// all the same, and one that comes into what leaves, or that has been told already when a script puts what
// it is in into a place, never hears that it left: a WorldModel is then still stepped, a controller still
// hears of frames, and players still appear at a SpawnLocation.
using Held = std::shared_ptr<char>;
static Held heldOf(char *object) { return ((std::weak_ptr<char> *)(object + 8))->lock(); }
static bool within(const char *object, const char *above) {
    while (object && object != above) object = parentOf(object);
    return object;
}
// What an object in `in` is in, from there on up to the first that `other` is in as well.
static std::vector<Held> waysOf(char *in, char *other) {
    std::vector<Held> ways;
    for (; in && !within(other, in); in = parentOf(in)) {
        auto held = heldOf(in);
        if (!held) break;
        if (ways.empty()) ways.reserve(8);
        ways.push_back(std::move(held));
    }
    return ways;
}
// Studio changes a copy of the list where somebody holds it.
static std::shared_ptr<std::vector<Held>> childrenOf(char *object) {
    return *(std::shared_ptr<std::vector<Held>> *)(object + at(0x2fd84d8, 0x70));
}

// Who has been told what in the moves that a stack is in.
struct Told {
    uintptr_t frame, lowest;
    size_t depth = 0, moves = 0; // how many moves it is in, one inside the other, and how many there have been
    // While nothing has moved inside the outermost one: what has been told that it leaves, which ones it
    // leaves, and how many of those the last one has been told of.
    std::vector<char *> gone;
    const std::vector<Held> *ways = nullptr;
    size_t last = 0;
    // From then on: who was told that it left which one, and not that it came back.
    bool inside = false;
    std::set<std::pair<char *, char *>> left;
    std::map<char *, Held> held; // so that none of those can be another object soon
    bool quiet = false; // no script is to hear of what is told now
    void leaves(char *object, char *above) {
        if (!inside) return;
        left.emplace(object, above);
        for (auto one : {object, above})
            if (!held.count(one)) held[one] = heldOf(one);
    }
};
static ShortLock toldGuard;
static std::vector<Told *> told;
static Told *toldHere() {
    for (auto t : told)
        if (onStack(t->frame, t->lowest)) return t;
    return nullptr;
}
// One of the moves. An error can end it at any point.
struct Telling {
    Told own, *of;
    explicit Telling(uintptr_t frame) : own{frame, frame} {
        {
            std::lock_guard<ShortLock> lock(toldGuard);
            if (!(of = toldHere())) told.push_back(of = &own);
        }
        if (of->depth++ && !of->inside) {
            of->inside = true;
            auto &gone = of->gone;
            for (size_t k = 0; k < gone.size(); ++k)
                for (size_t i = 0, n = k + 1 == gone.size() ? of->last : of->ways->size(); i < n; ++i) of->leaves(gone[k], (*of->ways)[i].get());
        }
        ++of->moves;
    }
    ~Telling() {
        if (--of->depth) return;
        std::lock_guard<ShortLock> lock(toldGuard);
        told.erase(std::find(told.begin(), told.end(), of));
    }
    Telling(const Telling &) = delete;
};

struct Missing { Held what, above; };
struct Way {
    Told &told;
    char *object, *in, *other; // its parent, and the one that it leaves that for, or the one it had
    size_t moves; // how many there had been when it began
    std::vector<Held> ways;
    Way(Told &told, char *object, char *in, char *other)
        : told(told), object(object), in(in), other(other), moves(told.moves), ways(waysOf(in, other)) {}
    // Nothing has to be looked at while nothing else moved.
    bool alone() const { return told.moves == moves; }

    void leaves(const Held &what) {
        if (!alone() && !within(what.get(), object)) return;
        tellLeft(what);
        if (auto all = childrenOf(what.get()))
            for (auto &child : *all) leaves(child);
    }
    __attribute__((noinline)) void tellLeft(const Held &what) {
        if (!told.inside) told.gone.push_back(what.get()), told.last = 0;
        std::vector<Held> now;
        for (auto &above : alone() ? ways : (now = waysOf(in, other))) {
            if (!alone() && !(within(what.get(), object) && within(in, above.get()))) break;
            tellLeft(what, above.get());
        }
    }
    void tellLeft(const Held &what, char *above) {
        ++told.last;
        told.leaves(what.get(), above);
        (*(void (***)(char *, const Held *))above)[at(0x2fd85b4, 0x1f8) / 8](above, &what);
    }

    // Who in an object has not been told that it leaves which one.
    void missing(const Held &what, const std::vector<Held> &ways, std::vector<Missing> &found) {
        for (auto &above : ways)
            if (!told.left.count({what.get(), above.get()})) found.push_back({what, above});
        if (auto all = childrenOf(what.get()))
            for (auto &child : *all) missing(child, ways, found);
    }

    void comes(char *what) {
        tellCame(what);
        if (auto all = childrenOf(what))
            for (auto &child : *all) comes(child.get());
    }
    __attribute__((noinline)) void tellCame(char *what) {
        std::vector<Held> now;
        for (auto &held : alone() ? ways : (now = waysOf(in, other))) {
            auto above = held.get();
            if (!alone() && (what == above || !within(what, above))) continue;
            told.left.erase({what, above});
            (*(void (***)(char *, char *))above)[at(0x2fd83d4, 0x1f0) / 8](above, what);
        }
    }
};

static std::atomic<int> quietOnes; // how many stacks have something to tell that no script is to hear of
extern "C" void tellLeaves(const Held *what, char *from, char *to) {
    Telling telling((uintptr_t)__builtin_frame_address(0));
    auto &told = *telling.of;
    auto object = what->get();
    Way way(told, object, from, to);
    if (!told.inside) told.ways = &way.ways;
    way.leaves(*what);
    // The second time it is what a script put in when it heard of the first. One that does so for each
    // that leaves would go on for good.
    for (int turn = 0; turn < 100 && !way.alone(); ++turn) {
        auto now = told.moves;
        std::vector<Missing> missing;
        way.missing(*what, waysOf(from, to), missing);
        if (missing.empty()) break;
        struct Quiet {
            bool &quiet, before;
            Quiet(bool &quiet, bool now) : quiet(quiet), before(quiet) { ++quietOnes, quiet |= now; }
            ~Quiet() { quiet = before, --quietOnes; }
        } quiet(told.quiet, turn);
        for (auto &m : missing) {
            auto one = m.what.get(), above = m.above.get();
            if (told.moves == now ||
                (within(one, object) && within(from, above) && !within(to, above) && !told.left.count({one, above})))
                way.tellLeft(m.what, above);
        }
    }
}
// Studio leaves this out for one that moves up to something above it.
extern "C" void tellComes(char *object, char *to, char *from) {
    Telling telling((uintptr_t)__builtin_frame_address(0));
    Way(*telling.of, object, to, from).comes(object);
}
// What tells the scripts that something leaves an object, or null when none listens.
extern "C" void *leavesHeard(char *object) {
    if (quietOnes) {
        std::lock_guard<ShortLock> lock(toldGuard);
        auto told = toldHere();
        if (told && told->quiet) return nullptr;
    }
    return ((decltype(&leavesHeard))(base + 0x2fe3f20))(object);
}

// Studio lets no script run while it deletes an object, and ended itself if one was about to. But an
// object can change its place as it goes: a Humanoid out of the Workspace takes along the TouchInterests
// it had put into parts, and a script can hear of those. So it hears of them a little later, the way it
// does everything where Workspace.SignalBehavior is Deferred.
static bool deleting() { return ((char *(*)())(base + 0x2f65f2c))()[at(0x47cd2e4, 0x20)] & 4; }
// Studio times how long the textures of a player's character take. It counts a beginning and an end only
// while the player has that character. One that got it in between has an end without a beginning, whose time
// the report would read from an empty list.
extern "C" bool looksDone(void *times, char *humanoid, double when, void *files) {
    auto count = [&](int list) { return ((const std::vector<double> *)(humanoid + list))->size(); };
    return count(at(0x5dcae1c, 0xbf0)) > count(at(0x5dcb168, 0xc08)) &&
           ((decltype(&looksDone))(base + 0x5dcb0bc))(times, humanoid, when, files);
}

// As in spare.rs. A Humanoid comes into a world, its accessories get their welds in the middle of that, and
// a script that hears of one takes it out. Its world is gone then, and what it does there was only begun
// after that. A script that heard of its new parents first can have taken it out as well.
struct WorldSettings { uintptr_t bits; ~WorldSettings() {} }; // returned in x8
static bool inWorld(char *humanoid) { return *(void **)(humanoid + at(0x5d5b190, 0x828)); }
extern "C" void humanoidComes(char *humanoid) {
    if (!inWorld(humanoid)) ((std::shared_ptr<void> *)(humanoid + at(0x5d5b154, 0x830)))->reset();
    else if (((void *(*)(char *))(base + 0x522d850))(humanoid)) ((decltype(&humanoidComes))(base + 0x5d5ba98))(humanoid);
}
extern "C" void humanoidListed(void *list, char *humanoid) {
    if (inWorld(humanoid)) ((decltype(&humanoidListed))(base + 0x5d99a70))(list, humanoid);
}
WorldSettings worldSettings(const char *) __asm__("_worldSettings");
WorldSettings worldSettings(const char *world) {
    static const char none[0x1000]{}; // a world without settings of its own
    return ((decltype(&worldSettings))(base + 0x2b3f8c))(world ? world : none);
}
extern "C" void worldTakes(void *world, void *humanoid) {
    if (world) ((decltype(&worldTakes))(base + 0x2b7f80))(world, humanoid);
}

// To compare what a gamepad could select next, Studio gets the layouts of the objects, which scripts hear
// of. One may take out or destroy any of the objects, while Studio goes on with bare pointers. So scripts
// hear of that later too, once the next object is found. The same goes for the modal buttons, which Studio
// looks through in each frame while the mouse is locked.
static thread_local int searches;
struct Searching {
    Searching() { ++searches; }
    ~Searching() { --searches; }
};
struct Moved { Moved(Moved &&); ~Moved(); }; // made in place, so never moved
extern "C" void selectNext(void *service, void *way, void *input, void *from, void *moved) {
    Searching now;
    new (moved) Moved(((Moved (*)(void *, void *, void *, void *))(base + 0x589b1c8))(service, way, input, from));
}
extern "C" void *selectIn(void *service, void *container) {
    Searching now;
    return ((decltype(&selectIn))(base + 0x58a07d8))(service, container);
}
extern "C" void *selectFirst(void *service) {
    Searching now;
    return ((decltype(&selectFirst))(base + 0x58a0964))(service);
}
extern "C" void *selectNear(void *service, void *gone) {
    Searching now;
    return ((decltype(&selectNear))(base + 0x58a09b8))(service, gone);
}
extern "C" bool modalShows(void *place) {
    Searching now;
    return ((decltype(&modalShows))(base + 0x63d6ce0))(place);
}
extern "C" bool hearsLater(char *event) {
    auto place = ((void *(*)(void *))(base + 0x1c67a4))(*(void **)(event + at(0x4740c68, 0x48)));
    return place && (((bool (*)(void *))(base + 0x5230fcc))(place) || deleting() || searches);
}
// The same for a thread that waits for an event. Studio has a list for what comes while other threads
// clean up its Luau, and empties it when they are done.
static bool cleanedByOthers(void *scripts) { return ((bool (*)(void *))(base + 0x3396570))(scripts); }
extern "C" bool goesOnLater(void *scripts) { return cleanedByOthers(scripts) || deleting() || searches; }
// Nobody empties that list otherwise, so this takes the one of `hearsLater`. What Studio puts there knows
// the wait only weakly. The event has let go of it by now, and without it the thread would never go on, so
// the call holds it.
struct WaitDoes { void (*run)(char *), (*copy)(char *, const char *), (*move)(char *, char *), (*end)(char *); };
struct WaitCall { char *held; size_t size, align; uintptr_t does; }; // the last with three bits of its own
static const WaitDoes *waitDoes; // Studio's own
static bool holdWait(const char *held) {
    auto wait = ((const std::weak_ptr<void> *)held)->lock();
    alignas(Object) char stays[sizeof(Object)];
    return wait && new (stays) Object(std::move(wait));
}
static const WaitDoes holdsWait = {
    [](char *held) { waitDoes->run(held); },
    [](char *to, const char *from) { waitDoes->copy(to, from), holdWait(to); },
    nullptr,
    [](char *held) {
        alignas(Object) char stays[sizeof(Object)];
        memcpy(stays, held, sizeof stays);
        waitDoes->end(held);
        ((Object *)stays)->~Object();
    }
};
extern "C" void putOff(char *lists, void *event, WaitCall *call) {
    if (holdWait(call->held)) {
        waitDoes = (const WaitDoes *)(call->does & ~7ul);
        call->does = (uintptr_t)&holdsWait | (call->does & 7);
    }
    auto there = cleanedByOthers(lists - at(0x473df4c, 0x1078));
    auto put = there ? base + 0x4810314 : base + 0x48102d8;
    ((decltype(&putOff))put)(lists, event, call);
}

// Scripts that work in parallel only read, but a text's size is worked out by that, and changes, and the
// first read of GuiService.AutoSelectGuiEnabled makes a service. Studio has a list for the events of that
// time, which it goes through once the scripts are back in step, but ended itself if somebody listens to
// all of an object's changes or children. That goes on the list as well.
struct Change { const void *kind, *property; };
struct NewChild { const void *kind; Object object; bool made; };
struct Event { std::weak_ptr<char> listeners; int about; Change change; NewChild child; };
using Later = std::shared_ptr<const Event>;
static void tellNow(const Later *l) {
    const void *what = (*l)->about ? (const void *)&(*l)->change : &(*l)->child;
    if (auto listeners = (*l)->listeners.lock())
        ((void (*)(char *, const int *, const void **))(base + 0x2f707d0))(listeners.get(), &(*l)->about, &what);
}
static void copyLater(Later *to, const Later *from) { new (to) Later(*from); }
static void moveLater(Later *to, Later *from) { new (to) Later(std::move(*from)); }
static void endLater(Later *l) { l->~Later(); }
static void *parallelEvents() { return ((void *(*)())(base + 0x42e4108))(); }
extern "C" void tellLater(char *listeners, const int *about, const void **what) {
    enum { childComes = 0, changes = 2 };
    if (*about != changes && *about != childComes)
        ((void (*)(const char *, const char *))(base + 0x42dcff8))("Attempted unsafe deferred signal invocation - this signal invocation isn't safe during parallel execution.", "");
    // How Studio calls such a function, with what it holds. The bits say that it is in place and has an end.
    static const void *const does[] = {(void *)tellNow, (void *)copyLater, (void *)moveLater, (void *)endLater};
    struct Call { alignas(8) char held[24]; uintptr_t does; } call;
    auto object = ((std::weak_ptr<void> *)(listeners - at(0x2f6efdc, 0x48) + 8))->lock();
    if (!object) return; // it is being deleted
    auto event = std::make_shared<Event>();
    event->listeners = std::shared_ptr<char>(object, listeners);
    event->about = *about;
    if (*about == changes) event->change = *(const Change *)*what;
    else event->child = *(const NewChild *)*what;
    new (call.held) Later(std::move(event));
    call.does = (uintptr_t)does | 6;
    ((void (*)(void *, Call *))(base + 0x18978))(parallelEvents(), &call); // which takes it
}

// AudioPlayer:Cancel looks the number of a planned start or stop up in a table that marks its own empty
// places with -1 and -2, and took those for one that is planned. Studio's numbers start at 0.
extern "C" bool cancelPlan(void *plans, long number) {
    return number >= 0 && ((decltype(&cancelPlan))(base + 0x3a24708))(plans, number);
}

// Blockcast refuses a side over 512, but takes a negative one of any length and walks through the space it
// spans: a few milliseconds down to here, seconds soon after, and for good at last.
struct Hit { Hit(Hit &&); ~Hit(); }; // made in place, so never moved
static void checkBlock(const float *size) {
    if (std::any_of(size, size + 3, [](float side) { return std::isfinite(side) && side < -16384; }))
        ((void (*)(const char *))(base + 0x42deba8))("Invalid size, no side can be less than -16384");
}
extern "C" void castBlock(long shape, void *from, const float *size, void *along, void *rules, void *space, void *hit) {
    checkBlock(size);
    new (hit) Hit(((Hit (*)(long, void *, const float *, void *, void *, void *))(base + 0x3824e8))(shape, from, size, along, rules, space));
}
// Earlier Studio also has a path with the world first and no separate space.
static uintptr_t worldCast = base + 0x3824ec;
extern "C" void castInWorld(void *world, long shape, void *from, const float *size, void *along, void *rules, void *hit) {
    checkBlock(size);
    new (hit) Hit(((Hit (*)(void *, long, void *, const float *, void *, void *))worldCast)(world, shape, from, size, along, rules));
}

// IsRegion3Empty goes through the terrain of the region in blocks of 128 studs. Studio itself refuses a
// region whose three sides are huge, but not one with two: this many blocks take it some seconds, and
// those of a region across the whole space hours.
extern "C" bool groundIn(void *ground, const char *region) {
    auto size = (const float *)(region + at(0x38103c, 0x2c) + 4); // behind its CFrame
    if ((size[0] / 128. + 1) * (size[1] / 128. + 1) * (size[2] / 128. + 1) > 268435456)
        ((void (*)(const char *))(base + 0x42deba8))("Region is too large");
    return ((decltype(&groundIn))(base + 0x21c150))(ground, region);
}

// How many cells a box has, from its lowest and highest corner. Terrain:ReplaceMaterial refuses too many.
// A box without width has none, but Studio went through its height and depth all the same, which takes
// years if a script's region reaches from something that is no number across the whole space.
extern "C" size_t cellsOf(const int *box) {
    size_t lines = 1;
    for (int i = 0; i < 3; ++i)
        if (__builtin_mul_overflow(lines, std::max(long(box[i + 3]) - box[i], 1l), &lines)) lines = SIZE_MAX;
    return std::max(((decltype(&cellsOf))(base + 0x4af3e38))(box), lines);
}

// The names of a MarkerCurve. In the older of their two forms, 0, they stand one behind the other up to a
// line's end. Without one, Studio read the last byte for ever, and if that is 0, each time was one more
// name, until the memory was full. It stops after 65 bytes without either. Cut short, the same data is
// damaged to Studio too.
extern "C" size_t markerNames(void *names, const std::string &data, size_t from) {
    auto read = (decltype(&markerNames))(base + 0x5c1e538);
    auto word = [&](size_t at) { unsigned w; memcpy(&w, data.data() + at, 4); return w; };
    if (data.size() >= from + 8 && !word(from) && word(from + 4) > 1) {
        auto rest = std::string_view(data).substr(from + 8);
        size_t end;
        while ((end = rest.substr(0, 65).find_first_of(std::string_view("\0\n", 2))) != rest.npos && !rest[end])
            rest.remove_prefix(end + 1);
        if (rest.empty()) return read(names, data.substr(0, from + 4), from);
    }
    return read(names, data, from);
}

// A script asks for a way between two points. Studio refuses more than 3000 studs, but not a distance
// that is no number, as when one height isn't, and then builds its map of every square between the two,
// with the place locked and until the memory is full. Where they are few enough it finds no way in the
// end, without an error, and so it does at once from a point at no place to itself.
extern "C" void askWay(void *finder, const float *from, const float *to, void *found, void *failed) {
    static const float nowhere[] = {INFINITY, INFINITY, INFINITY};
    auto square = (unsigned (*)(const float *))(base + 0x1394840); // of 64 studs, x and z in 16 bits each
    auto apart = [](unsigned a, unsigned b) { return std::abs(short(a) - short(b)); };
    auto a = square(from), b = square(to);
    float far = 0;
    for (int i = 0; i < 3; ++i) far += (to[i] - from[i]) * (to[i] - from[i]);
    if (!(std::sqrt(far) > 3000) && std::max(apart(a, b), apart(a >> 16, b >> 16)) > 3000 / 64 + 2) from = to = nowhere;
    ((decltype(&askWay))(base + 0x13831d8))(finder, from, to, found, failed);
    // Building the first navigation mesh needs several whole steps in Edit.
    needSteps(250);
}

// As in spare.rs. A script gives a PathfindingLink another label or direction, and Studio changes the link
// in its map of ways. One that has only just come into the place isn't there yet when DescendantAdded tells
// of it, and Studio ended over that. It is put there right afterwards, as it is then.
void changeLink(char *link) {
    if (*(void **)(link + at(0x1395858, 0x1a0) - at(0x1395ab8, 0xb8))) ((decltype(&changeLink))(base + 0x1395ab8))(link);
}

// A layout measures an interface and goes through it to give each object its place. What needs another
// layout by that gets it at once, and what changed told the scripts, while the layout around it went on
// through lists that they could change, with nodes that they could destroy. They hear of it when the
// outermost layout is over, which is still before anybody has an answer from it. What moves the parts of a
// rig counts as one.
using News = std::vector<std::pair<Object, std::function<void()>>>;
struct Layout { uintptr_t frame, lowest; News *news; };
static std::mutex layoutGuard;
static std::vector<Layout> layouts;
static std::atomic<size_t> laying; // how many there are, mostly none
// The one that the caller is in. A task can go on on another thread meanwhile, but its stack stays with it.
static Layout *layoutHere() {
    for (auto &l : layouts)
        if (onStack(l.frame, l.lowest)) return &l;
    return nullptr;
}
static bool afterLayout(const std::weak_ptr<void> &object, std::function<void()> tell) {
    auto held = object.lock();
    if (!held) return false; // it is being deleted
    std::lock_guard<std::mutex> hold(layoutGuard);
    auto layout = layoutHere();
    if (layout) layout->news->emplace_back(std::move(held), std::move(tell));
    return layout;
}
// Clang treats a naked function containing only assembly as unable to throw. Keep the
// entry in file-scope assembly so callers unwind normally when Studio throws a script
// error (for example, IKMoveTo on something other than a part).
#define STUDIO_ENTRY(result, name, args, code) \
    extern result name args __asm__("_" #name); \
    __asm__(".text\n.p2align 2\n_" #name ":\n" code)
#define RESUME(name) "adrp x16, _" #name "@PAGE\nldr x16, [x16, _" #name "@PAGEOFF]\nbr x16"

STUDIO_ENTRY(void, studioLayOut, (void *, void *, int, bool),
             "stp d9, d8, [sp, #-0x70]!\nstp x28, x27, [sp, #0x10]\n" RESUME(nodeLaidOut));
// Lets the scripts hear of what changes in `does` when it is over, and in others around it.
template <typename Does> static void tellAfter(Does does) {
    News news;
    auto frame = (uintptr_t)__builtin_frame_address(0);
    {
        std::lock_guard<std::mutex> hold(layoutGuard);
        if (layoutHere()) frame = 0;
        else layouts.push_back({frame, frame, &news}), laying = layouts.size();
    }
    if (!frame) return does();
    {
        struct End {
            uintptr_t frame;
            ~End() {
                std::lock_guard<std::mutex> hold(layoutGuard);
                layouts.erase(std::find_if(layouts.begin(), layouts.end(), [&](auto &l) { return l.frame == frame; }));
                laying = layouts.size();
            }
        } end{frame};
        does();
    }
    for (auto &told : news) told.second();
}
extern "C" void layOut(void *node, void *room, int why, bool all) {
    auto lay = [=] { studioLayOut(node, room, why, all); };
    if (!parallelEvents()) return tellAfter(lay);
    // Studio already queues notifications here. A query can lay out an
    // entire tree. Only this task can read it while layout is in progress.
    static uintptr_t guard = 1;
    static std::atomic<uintptr_t> owner{0};
    if (calledFrom(owner)) return lay();
    StudioLock hold(guard);
    owner = (uintptr_t)__builtin_frame_address(0);
    struct Clear { ~Clear() { owner = 0; } } clear;
    lay();
}
// WorldRoot:IKMoveTo goes through the parts it has moved and tells of each. A script that took one of them
// away then ended Studio, which looks at the rest of them, and at the world of the first.
STUDIO_ENTRY(void, studioMoveByJoints, (void *, void *, void *, int, float, float),
             "stp d9, d8, [sp, #-0x50]!\nstp x28, x27, [sp, #0x10]\n" RESUME(movedByJoints));
extern "C" void moveByJoints(void *world, void *part, void *to, int collisions, float stiff, float turning) {
    tellAfter([=] { studioMoveByJoints(world, part, to, collisions, stiff, turning); });
}
// The IKControls of all Animators in a step of the game. Each goes through what is in its chain and tells of
// every part and Attachment as it moves that. A script that gave the IKControl another chain then ended
// Studio, which went on with the old one.
extern "C" void animatorsStep(void *all) {
    tellAfter([=] { ((decltype(&animatorsStep))(base + 0x5b7b56c))(all); });
}
extern "C" void tellChange(char *object, const Change *what) {
    static const auto tell = (decltype(&tellChange))(base + 0x2f6ef68);
    if (laying && afterLayout(*(std::weak_ptr<void> *)(object + 8), [object, what = *what] { tell(object, &what); })) return;
    tell(object, what);
}
// A UIPageLayout tells of the page that comes and of the one that goes while it goes through all of them.
extern "C" void turnPage(char *pages, const Object *page, bool leaves) {
    auto tell = (void (*)(char *, const Object *))(leaves ? base + 0x62d3a34 : base + 0x62d38a0);
    if (laying && afterLayout(*(std::weak_ptr<void> *)(pages + at(0x62d38c0, 8)), [=, page = *page] { tell(pages, &page); })) return;
    tell(pages, page);
}

// A row of a UITableLayout asks its table for the size it needs, and can have left the table already. It
// then needs what any other object needs.
struct NodeSize { float width, height; };
static NodeSize measureRow(char *row) {
    auto table = *(void **)(row + at(0x62d0970, 0x78));
    return ((decltype(&measureRow))(table ? base + 0x62d0944 : base + 0x62bf9d8))(row);
}

// A joint in the world gets another part, as the one inside a Humanoid does with each new root part.
// Studio takes it out and puts it in again without a word to the bodies, whose lists the threads of the
// physics go by. The old one still had the joint there when the Humanoid was freed. Both list anew here.
extern "C" void jointLeaves(void *world, void *joint) {
    ((void (*)(void *))(base + 0x233fcc))(joint);
    ((void (*)(void *, void *))(base + 0x2b631c))(world, joint);
}
extern "C" void jointEnters(void *world, void *joint) {
    ((void (*)(void *, void *))(base + 0x2b6324))(world, joint);
    ((void (*)(void *))(base + 0x233fcc))(joint);
}

// GeometryService:SweepPartAsync goes on up to the number of its positions less one, which has no end for
// none. An empty result is an error of its own on Windows, and here too.
extern "C" uintptr_t sweepBegins(void *parts, char *job) {
    ((void (*)(void *))(base + 0x3b98268))(parts);
    auto positions = (uintptr_t *)(job + at(0x49af57c, 0x70));
    if (positions[0] != positions[1]) return base + 0x49af568;
    ((void (*)(char *, int))(base + 0x49be9ac))(job + at(0x49af65c, 0xa0), -3);
    return base + 0x49af6a4;
}

// At the end of a step Studio tells what touches a part bound with BindToCollisionSummaries, from the
// solver's notes, which have only addresses of bodies. This comes before: it destroys what fell into the
// void, with whatever the game does at that. A part that fell off a bound one was freed when Studio told
// of it. What touches a bound one stays until then. As parts_fall and touches_told in spare.rs.
struct Touching {
    char *world;
    std::set<char *> bound;
    std::map<char *, Object> held;
};
static std::mutex touchGuard;
static std::vector<Touching> touching;
static void noteTouch(Touching *t, char *const *note) {
    char *bodies[] = {*(char **)((char *)note + at(0x5249fcc, 8)), *(char **)((char *)note + at(0x524a004, 0x10))};
    if (!t->bound.count(bodies[0]) && !t->bound.count(bodies[1])) return;
    for (auto body : bodies) {
        auto part = *(char **)(body + at(0x5234c5c, 0x220));
        if (part && !t->held.count(body)) t->held[body] = ((std::weak_ptr<void> *)(part + 8))->lock();
    }
}
extern "C" void partsFall(char *world) {
    if (auto bindings = *(char **)(world + at(0x523492c, 0x1410))) {
        auto first = *(char **)(bindings + at(0x5234934, 8)), end = *(char **)(bindings + at(0x5234934, 16));
        if (first != end) {
            Touching now{world};
            for (; first != end; first += at(0x5234ad8, 0x58)) now.bound.insert(*(char **)first);
            ((void (*)(void *, decltype(&noteTouch), Touching *))(base + 0x2bd684))(*(void **)(world + at(0x5234940, 0x408)), noteTouch, &now);
            std::lock_guard<std::mutex> hold(touchGuard);
            touching.push_back(std::move(now));
        }
    }
    ((decltype(&partsFall))(base + 0x523371c))(world);
}
extern "C" void touchesTold(char *world) {
    ((decltype(&touchesTold))(base + 0x52348f4))(world);
    std::vector<Touching> over; // let go of the parts after unlocking
    std::lock_guard<std::mutex> hold(touchGuard);
    for (auto it = touching.begin(); it != touching.end();) {
        if (it->world != world) { ++it; continue; }
        over.push_back(std::move(*it));
        it = touching.erase(it);
    }
}

// Before a place that Roblox knows goes into a file, recovery copies too, Studio uploads its new unions,
// and the place stood still until Roblox had taken or refused each. The uploads now go on beside it, as in
// the Windows build (spare.rs): the file has the union itself, as after a refusal, and the next save the link.
static thread_local struct { bool now, pending; } toFile;
struct Uploaded { void *task; uint64_t state; };
extern "C" Uploaded uploadToFile(void *task, unsigned how, void *place) {
    struct Ended { ~Ended() { toFile = {}; } } ended;
    toFile = {true, false};
    return ((decltype(&uploadToFile))(base + 0x1879274))(task, how, place);
}
// Waits for the uploads of an object and gives it their links. False: there are none.
extern "C" bool endUploads(void *publisher, char *object) {
    if (toFile.now)
        for (auto one = *(char **)(object + at(0x5152194, 0x10)); one; one = *(char **)one) {
            auto result = *(char **)(one + at(0x51521ac, 0x28));
            if (!result || __atomic_load_n(result + at(0x516b93c, 0x70), __ATOMIC_ACQUIRE)) continue;
            toFile.pending = true;
            return false;
        }
    return ((decltype(&endUploads))(base + 0x5152168))(publisher, object);
}
// After an upload without a link Studio forgets all of the place's, and starts each anew at the next save.
// Those on their way it finds again then.
extern "C" void forgetUploads(void *publisher, void *whose, unsigned how) {
    if (!toFile.pending) ((decltype(&forgetUploads))(base + 0x51534b8))(publisher, whose, how);
}
// It finds the upload of a union by a key from its two pieces of data. Studio gives none to a union
// without one of them, whose upload each save would then start again.
extern "C" void keyUnion(char *keys, char *shape) {
    if (!toFile.now) return;
    size_t hash = 0;
    for (auto data : {at(0x33681c, 0x378), at(0x3367f0, 0x388)})
        hash = hash * 31 + std::hash<std::string>()(*((const std::string *(*)(char *))(base + 0x42e2648))(shape + data));
    char text[17];
    snprintf(text, sizeof text, "%016zx", hash);
    std::pair<const std::string, std::string> key("csgPublish", text);
    *(float *)(keys + at(0x336970, 0x20)) = 1; // which Studio sets next, and the map needs for this
    ((void (*)(char *, const void *, const void *))(base + 0x73f8))(keys, &key, &key);
}

// Studio takes every part of a selector behind a pseudo element for another one and reads its class. `.a`
// has none, so a rule for it within one for `::UICorner` ended Studio. Nothing matches it.
struct Selector { char *parts; uint32_t count; };
extern "C" int nextPart(char *reached) {
    auto selector = *(const Selector **)reached;
    unsigned next = (uint8_t)reached[at(0x4fcfb4, 0x18)];
    for (auto n = next; n < selector->count; n++)
        if (!*(void **)(selector->parts + n * at(0x4fcce4, 0xb8) + at(0x4fccfc, 0x88))) return -1;
    return next;
}

// To make room for the "…" Studio takes glyphs off the last row of a text and lays out the rest again, from
// where its first run starts to where its last one ends. With words in both directions that can be nothing.
// Then no row was left, and Studio wrote the "…" over the memory before the rows. Such a text gets the empty
// row that others start with, as in the Windows build (headless.rs).
extern "C" void cutRow(void *fonts, char *text, float *height, void *width, const float *scale, void *glyphs, void *cache) {
    ((decltype(&cutRow))(base + 0x5462e4))(fonts, text, height, width, scale, glyphs, cache);
    if (*(const uint32_t *)(text + at(0x5472b0, 0xe0))) return;
    struct { uint64_t runs[5]; bool above; } row = {{}, text[at(0x547230, 0x317)] && text[at(0x547238, 0x318)]};
    ((void (*)(void *, const void *))(base + 0x53e61c))(text + at(0x5472ac, 0xd8), &row);
    *height = ((float (*)(void *, unsigned))(base + 0x53e8e8))(text, 0) * *scale;
}

// Where a part or a bone is by the joints that move it. Studio asks the same of what each joint hangs from,
// so joints in a ring under an IKControl had no end, as in the Windows build (spare.rs). An object that is
// asked about while its own answer is on its way gets the one of an object that is gone, and so does one at
// the end of a chain that takes too much of the stack. The smallest there is has 8 MiB.
struct Pose { float turn[9], at[3]; };
static thread_local std::vector<void *> posed; // those under way
extern "C" Pose poseOf(char *asked) {
    static thread_local char *first;
    struct Under {
        char here;
        ~Under() { posed.pop_back(); }
    } under;
    auto object = *(void **)(asked + at(0x5bedf48, 0x38));
    if (posed.empty()) first = &under.here;
    bool ring = first - &under.here > 4 << 20 || std::find(posed.begin(), posed.end(), object) != posed.end();
    posed.push_back(object);
    return ring ? Pose{{1, 0, 0, 0, 1, 0, 0, 0, 1}} : ((decltype(&poseOf))(base + 0x5bedf14))(asked);
}

// The part that an attachment of an AnimationConstraint belongs to. An IKControl looks for the limits of such
// a joint and has a way for one without a part, but had none for one without an attachment.
extern "C" void *partWith(void *attachment) {
    return attachment ? ((decltype(&partWith))(base + 0x2e2628))(attachment) : nullptr;
}

// A UIDragDetector moves its object, then turns it. A script that hears of the first can set the drag anew or
// end it, and Studio then read how far to turn the object from memory that it had freed. What moves it stays
// until it is done, as in the Windows build (spare.rs).
extern "C" void moveDragged(void *mover, void (*move)(void *, float, float, float), const char *detector,
                            float x, float y, float turn) {
    auto held = *(const Object *)(detector + at(0x706f938, 0x1d8));
    move(mover, x, y, turn);
}
// It also asks how far its ReferenceUIInstance is turned without a look if there is one.
extern "C" const float *referenceTurn(void *reference) {
    static const float none = 0;
    return reference ? ((decltype(&referenceTurn))(base + 0x632b5e8))(reference) : &none;
}

// GeometryService makes a solid on a thread of its own and reads the EditableMeshes of its parts there, while
// scripts can change them, and Studio then read memory that it had freed. So a job has each mesh as it was when
// a script asked for the solid, as in the Windows build (spare.rs). It reads copies of its parts, which share
// their EditableMeshes.
static bool isA(const char *object, uintptr_t kind);
struct Mesh { struct { char *begin, *end, *room; } lists[10]; };
struct Operand {
    const char *job;
    void *edited;
    Mesh mesh;
    ~Operand() { ((void (*)(Mesh *))(base + 0x326934))(&mesh); }
};
static std::mutex operandsGuard;
[[clang::no_destroy]] static std::vector<std::unique_ptr<Operand>> operands;
static Mesh readMesh(void *edited) {
    auto inside = ((void *(*)(void *))(base + 0x585e2c4))(edited);
    return ((Mesh (*)(void *))(base + 0x3c8ddd8))(inside);
}
static void dropOperands(const char *job) {
    std::lock_guard<std::mutex> lock(operandsGuard);
    operands.erase(std::remove_if(operands.begin(), operands.end(), [&](auto &o) { return o->job == job; }), operands.end());
}
// A job has its parts by now.
extern "C" void jobMade(void *lock, const char *name, const char *job) {
    ((void (*)(void *, const char *))(base + 0x2f24904))(lock, name);
    dropOperands(job);
    for (auto &part : *(const std::vector<std::shared_ptr<char>> *)(job + at(0x49a6d38, 8))) {
        auto edited = isA(part.get(), base + 0x40d7f4) ? ((void *(*)(void *))(base + 0x31b538))(part.get()) : nullptr;
        if (!edited) continue;
        std::unique_ptr<Operand> own(new Operand{job, edited, readMesh(edited)});
        std::lock_guard<std::mutex> lock(operandsGuard);
        operands.push_back(std::move(own));
    }
    needSteps(100); // Deliver the solid even when no renderer is running.
}
extern "C" void jobDone(void *place, void *parts, int kind, const char *job) {
    dropOperands(job);
    ((void (*)(void *, void *, int))(base + 0x49a815c))(place, parts, kind);
}
extern "C" void operandTaken(void *edited, Mesh *out, const char *job) {
    const Operand *own = nullptr;
    {
        std::lock_guard<std::mutex> lock(operandsGuard);
        for (auto &o : operands)
            if (o->job == job && o->edited == edited) own = o.get();
    }
    if (!own) {
        *out = readMesh(edited);
        return;
    }
    // It stays for as long as the job, which can ask for it again.
    for (int i = 0; i < 10; ++i) {
        auto &list = own->mesh.lists[i];
        size_t size = list.end - list.begin;
        auto to = size ? (char *)memcpy(((void *(*)(size_t))(base + 0x42d7680))(size), list.begin, size) : nullptr;
        out->lists[i] = {to, to + size, to + size};
    }
}
// Studio leaves out the numbers of a solid's faces if nothing it is made of has normals, UVs or colours, and
// reads them all the same. They count only for faces of the first part, and then there are none to tell apart.
extern "C" void solidJoined(void *last, char *made) {
    struct Numbers { unsigned *begin, *end, *room; };
    auto &corners = *(const Numbers *)(made + at(0x3b6c104, 0x60));
    auto &numbers = *(Numbers *)(made + at(0x3b6c0e8, 0x150));
    size_t faces = (corners.end - corners.begin) / 3;
    if ((size_t)(numbers.end - numbers.begin) < faces) {
        auto all = (unsigned *)((void *(*)(size_t))(base + 0x42d7680))(faces * sizeof(unsigned));
        std::fill_n(all, faces, 0);
        if (numbers.begin) ((void (*)(void *))(base + 0x42d769c))(numbers.begin);
        numbers = {all, all + faces, all + faces};
    }
    ((void (*)(void *))(base + 0x226204))(last); // the last local to be destroyed
}

// For a precise collision shape Studio lays a grid over a mesh, which it first brings to one size by its
// longest side. A mesh that has no size at all, or an endless one, ended Studio there. It has an error for a
// shape that did not come about.
struct Corners { const float (*at)[3]; void *triangles; size_t count; };
struct Shaped { bool there; float size; };
extern "C" Shaped shapeWorkedOut(const Corners *mesh, void *shape) {
    float longest = 0;
    for (int side = 0; side < 3; side++) {
        float low = INFINITY, high = -INFINITY;
        for (size_t i = 0; i < mesh->count; i++)
            low = fminf(low, mesh->at[i][side]), high = fmaxf(high, mesh->at[i][side]);
        longest = fmaxf(longest, high - low);
    }
    if (!(longest > 1e-30f && longest < 1e30f)) return {};
    return ((decltype(&shapeWorkedOut))(base + 0x3bc9928))(mesh, shape);
}

// While an object moves, the scripts can move others that Studio has not told of it yet, and an object can
// so come into one whose node is still inside its own. Studio threw an error then that nobody catches, or
// made a ring of them, through which it walked up for good. What is not in its place any more is taken out
// first, as it will be when it hears of the move.
using Node = std::shared_ptr<char>;
STUDIO_ENTRY(void, studioPlaceNode, (char *, const Node *),
             "sub sp, sp, #0x90\nstp x24, x23, [sp, #0x50]\n" RESUME(nodePlaced));
extern "C" void placeNode(char *node, const Node *above) {
    auto up = [](char *n) { return ((std::weak_ptr<char> *)(n + at(0x62c6240, 0x58)))->lock(); };
    if (above->get() != node && *above != up(node)) {
        // The way up can also end in a ring that this node is not in, so it is held against a node further
        // down, which is another one each time the way has doubled.
        Node here = *above, mark;
        for (size_t left = 1, way = 1; here && here.get() != node && here != mark; here = up(here.get()))
            if (!--left) mark = here, left = way *= 2;
        std::vector<Node> ring;
        if (here) {
            ring.push_back(here.get() == node ? *above : here);
            for (Node next; (next = up(ring.back().get())) != here;) ring.push_back(next);
            auto stays = [&](const Node &n) {
                auto objectOf = [](const Node &n) { return *(char **)(n.get() + at(0x62c6688, 0x80)); };
                auto object = objectOf(n), in = objectOf(up(n.get()));
                if (object == in) return false;
                while (object && object != in) object = parentOf(object);
                return object != nullptr;
            };
            ring.erase(std::remove_if(ring.begin(), ring.end(), stays), ring.end());
            if (ring.empty()) return;
        }
        const Node none;
        for (auto &n : ring) studioPlaceNode(n.get(), &none);
    }
    studioPlaceNode(node, above);
}

// A layout with a sort function sorts anew for each object that comes into it. One that the function itself
// takes out and puts back had that begin within the sort, and each of those began others: no end of it. Now
// the running one does it once more instead.
struct Sorting { uintptr_t frame, lowest; char *layout; bool again; };
static std::mutex sortingGuard;
static std::vector<Sorting *> sorting;
extern "C" void sortLayout(char *layout, int kind) {
    auto frame = (uintptr_t)__builtin_frame_address(0);
    Sorting own{frame, frame, layout, false};
    {
        std::lock_guard<std::mutex> hold(sortingGuard);
        for (auto s : sorting)
            if (s->layout == layout && onStack(s->frame, s->lowest)) {
                s->again = true;
                return;
            }
        sorting.push_back(&own);
    }
    struct End {
        Sorting *own;
        ~End() {
            std::lock_guard<std::mutex> hold(sortingGuard);
            sorting.erase(std::find(sorting.begin(), sorting.end(), own));
        }
    } end{&own};
    auto sort = (void (*)(char *))(kind == 0 ? base + 0x62bae68 : kind == 1 ? base + 0x62bbe3c : kind == 2 ? base + 0x62bce14 : base + 0x62bddec);
    sort(layout);
    if (own.again) sort(layout);
}

// StepPhysics of a WorldModel only notes the step, and Studio makes one of them a frame. One
// that has left the place by then has no RunService, which a step reads: Studio crashed there.
static void stepWorld(void *world, float seconds, const std::shared_ptr<void> &parts, bool all) {
    if (((void *(*)(void *))(base + 0x49792d8))(world))
        ((void (*)(void *, float, const std::shared_ptr<void> &, bool))(base + 0x37b04c))(world, seconds, parts, all);
}

// That of the Workspace steps for as long as its script says, which can be days, and Studio does nothing
// else meanwhile. A long one goes in parts here, with the same steps. Nobody waits for the rest once the
// place closes or its test ends. As in the Windows build (spare.rs). A number of steps that is too much for
// an int was two billion here. On Windows it is none.
static void stepWorkspace(void *world, float seconds, const std::shared_ptr<void> &parts, bool all) {
    auto step = (decltype(&stepWorkspace))(base + 0x5235a80);
    constexpr float longest = 1 / 240.f; // a step
    auto steps = std::ceil(seconds / longest);
    if (steps >= 0x1p31f) return;
    constexpr float most = 1024; // at once. Without a rounding, as it is a power of two.
    if (steps > most) {
        auto model = ((void *(*)(void *))(base + 0x49792d8))(world);
        const bool test = model && ((int (*)(void *))(base + 0x497e820))(model);
        // Rounded up, a step or the rest would take one more.
        const float each = std::min(seconds / steps, longest);
        for (; steps > most; steps -= most) {
            if (closing || (test && stopAsked)) return;
            step(world, each * most, parts, all);
        }
        seconds = each * steps;
        if (std::ceil(seconds / longest) > steps) seconds = std::nextafter(seconds, 0.f);
    }
    step(world, seconds, parts, all);
}

// A model whose streaming mode changes is noted by its address, on one of two lists, for the next
// step of the world's InstanceObjectManager. A model that leaves the world is taken off them, but one
// within it is not, and that step then read freed memory. As in the Windows build (models.rs).
static std::mutex notedGuard;
static std::vector<std::pair<void *, Object>> notedModels;
static void holdModel(void *manager, const char *model) {
    auto held = model ? ((const std::weak_ptr<void> *)(model + 8))->lock() : nullptr;
    if (!held) return;
    std::lock_guard<std::mutex> hold(notedGuard);
    notedModels.emplace_back(manager, std::move(held));
}
static std::vector<Object> takeModels(void *manager) {
    std::vector<Object> taken;
    std::lock_guard<std::mutex> hold(notedGuard);
    auto end = std::remove_if(notedModels.begin(), notedModels.end(), [&](auto &noted) {
        if (noted.first != manager) return false;
        taken.push_back(std::move(noted.second));
        return true;
    });
    notedModels.erase(end, notedModels.end());
    return taken;
}
extern "C" void noteModel(void *manager, const char *model, bool told) {
    holdModel(manager, model);
    ((decltype(&noteModel))(base + 0x6aee048))(manager, model, told);
}
extern "C" void noteModelAnew(void *manager, const char *model) {
    holdModel(manager, model);
    ((decltype(&noteModelAnew))(base + 0x6aee14c))(manager, model);
}
static void stepModels(void *manager) {
    auto held = takeModels(manager);
    ((decltype(&stepModels))(base + 0x6aea294))(manager);
}
static void deleteModels(void *manager) {
    takeModels(manager);
    ((decltype(&deleteModels))(base + 0x6aea25c))(manager);
}

// Studio's threads have no autorelease pool. In every test they list the cameras, and the
// names they read there stayed until exit.
struct Cameras { void *vector[3]; ~Cameras() {} }; // comes back in memory
__attribute__((used)) static Cameras listCameras() __asm__("_listCameras");
static Cameras listCameras() {
    @autoreleasepool { return ((Cameras (*)())(base + 0x3cd9214))(); }
}

// Studio builds the settings URLs on workers without a pool. Drain only the
// synchronous URL builders. The surrounding read can resume on another thread.
struct SettingsSource { void *p; ~SettingsSource() {} }; // unique_ptr returned in x8
__attribute__((used)) static SettingsSource makeSource(const char *, size_t, const char *, size_t) __asm__("_makeSource");
static SettingsSource makeSource(const char *a, size_t n, const char *b, size_t m) {
    @autoreleasepool { return ((decltype(&makeSource))(base + 0x7422798))(a, n, b, m); }
}

extern "C" id objc_autoreleaseReturnValue(id);
// Studio then logs the text of the URL, and with no pool that text stays until exit: two for
// each test, usually alone on their pages. There are only a few URLs, so give the same again.
extern "C" id settingsURL(void *source, const char *name, size_t size) {
    static std::mutex guard;
    static NSMutableSet *const known = [NSMutableSet new];
    id url;
    @autoreleasepool {
        id made = ((decltype(&settingsURL))(base + 0x7422cc4))(source, name, size);
        std::lock_guard<std::mutex> lock(guard);
        url = made ? [known member:made] : nil;
        if (!url && made && known.count < 64) [known addObject:made];
        url = [url ?: made retain];
    }
    return objc_autoreleaseReturnValue(url);
}

// VRService:RequestNavigation. mac.luau moves the head and the hands of a simulated
// headset with it, its axes 2^60 long. The service listens either to the headset (0)
// or to the engine's own simulation (1).
static void movePart(char *service, const float *to, int part) {
    constexpr float LONG = 1ll << 60;
    if (hypotf(hypotf(to[0], to[1]), to[2]) < LONG / 2)
        return ((void (*)(char *, const float *, int))(base + 0x4fa6a98))(service, to, part);
    float frame[12];
    for (int i = 0; i < 12; i++) frame[i] = i < 9 ? to[i] / LONG : to[i];
    for (int source = 0; source < 2; source++)
        ((void (*)(char *, int, const float *, int))(base + 0x4fa5e2c))(service, part, frame, source);
}
// Studio sets each view up in a task that has the view's place locked, and at its end the place on view
// builds its statistics anew. Once a test has just stopped that is another place, which has a task of
// its own: both filled one list, and Studio closed. A task leaves a place alone that it hasn't locked.
extern "C" void viewTold(char *api, bool on) {
    auto views = *(char **)(api + at(0x2a6e52c, 0x30));
    auto model = *(void **)(views + at(0x2a6ef38, 0x38));
    if (model && (lacks("mayWrite") || mayWrite(model))) ((decltype(&viewTold))(base + 0x2a6e52c))(api, on);
}
// Studio fills in its scripts' methods as it starts.
static void moveHeadset() {
    if (lacks("moveHeadset")) return;
    auto &requested = *(uintptr_t *)(base + 0xd14b9c8);
    if (requested == base + 0x4fa6a98) requested = (uintptr_t)movePart;
}

struct Canvas;
static void drawObjects(char *gui, Canvas *canvas);
static void soloStarted(char *const *task);

Object makeView(void *) __asm__("_reniumMakeView");
Object makeView(void *surface) {
    // Studio's sign-in page needs its own view before the host is connected.
    if (getenv("RENIUM_SIGN_IN") || currentView()) return ((Factory)(base + 0x8597444))(surface);
    // Decode on the Qt thread. A Run worker crashed draining the Objective-C
    // pool around Studio's setting registrations.
    pluginFlags();
    if (patchText().size >= 8 && replaceMethod(0xc6c5250, 0x1471c, (uintptr_t)destroyText))
        replaceMethod(0xcb75a88, 0x42e3160, (uintptr_t)moveText);
    replaceMethod(0xca064f0, 0x18739bc, (uintptr_t)checkText);
    replaceMethod(0xce63308, 0x8697e5c, (uintptr_t)uploadPlace);
    replaceMethod(0xc6db598, 0x178b6c, (uintptr_t)onDemand);
    copyForPlay = copyLocalPlace();
    replaceMethod(0xc81bd08, 0x64269dc, (uintptr_t)changeProvider);
    watchTrails();
    replaceMethod(0xcb83740, 0x44bff18, (uintptr_t)closeStream);
    replaceMethod(0xc8b8ca8, 0xb2edec, (uintptr_t)destroyService);
    replaceMethod(0xca46098, 0x2982ba8, (uintptr_t)deleteTestMonitor);
    replaceMethod(0xca46108, 0x2982dd0, (uintptr_t)deleteEditMonitor);
    replaceMethod(0xca461f0, 0x29837bc, (uintptr_t)askMonitor);
    if (replaceMethod(0xccd3d28, 0x663cdd4, (uintptr_t)attachLanguage))
        replaceMethod(0xcccc7a8, 0x65d4094, (uintptr_t)configureServer);
    replaceMethod(0xcccc7b0, 0x65d4118, (uintptr_t)openScript);
    replaceMethod(0xcccd770, 0x65f680c, (uintptr_t)analyzeScripts);
    replaceMethod(0xcc388c0, 0xe8d18, (uintptr_t)moveCounters);  // a new parent
    replaceMethod(0xcc38950, 0x57018, (uintptr_t)keepNumber);    // a child leaves
    replaceMethod(0xc7e1970, 0x63f32d8, (uintptr_t)moveSign);
    replaceMethod(0xc7e1b68, 0x6385e88, (uintptr_t)drawObjects);
    replaceMethod(0xc94f1a0, 0xe844f8, (uintptr_t)moveAd);
    replaceMethod(0xc7f30b8, 0x2fdf86c, (uintptr_t)moveDrag);
    replaceMethod(0xcd490d0, 0x706617c, (uintptr_t)moveByOffset);
    replaceMethod(0xcd49180, 0x7066abc, (uintptr_t)moveByScale);
    replaceMethod(0xcb7ef40, 0x4454ba4, (uintptr_t)tableGoes);
    replaceMethod(0xc78dc80, 0x5125e4, (uintptr_t)moveLink);
    replaceMethod(0xc9ea610, 0x1395ab8, (uintptr_t)changeLink);
    replaceMethod(0xc79cd90, 0x5b47c3c, (uintptr_t)trackComes);
    replaceMethod(0xc71dad8, 0x38bec8, (uintptr_t)partLeaves);
    replaceMethod(0xcc23400, 0x50f65d4, (uintptr_t)lockClosing);
    replaceMethod(0xcbb5990, 0x497fd40, (uintptr_t)closePlace);
    replaceMethod(0xcbb5998, 0x497fd74, (uintptr_t)deletePlace);
    replaceMethod(0xca31aa8, 0x2368510, (uintptr_t)startTeleports);
    replaceMethod(0xce418d8, 0x82a2140, (uintptr_t)deleteTest);
    replaceMethod(0xce41a50, 0x82a2e0c, (uintptr_t)endFromAction);
    replaceMethod(0xce41c00, 0x82a3834, (uintptr_t)giveArguments);
    replaceMethod(0xce41c08, 0x82a3a80, (uintptr_t)takeResult);
    replaceMethod(0xca020b8, 0x173f650, (uintptr_t)closePlaces);
    replaceMethod(0xc781150, 0x37b04c, (uintptr_t)stepWorld);
    replaceMethod(0xc91f680, 0x5235a80, (uintptr_t)stepWorkspace);
    replaceMethod(0xccb0a90, 0x62d0944, (uintptr_t)measureRow);
    replaceMethod(0xca44e48, 0x29079a0, (uintptr_t)soloStarted);
    replaceMethod(0xca4a2b0, 0x2a6e52c, (uintptr_t)viewTold);
    replaceMethod(0xc6cbe48, 0x8c414, (uintptr_t)takeFile);
    replaceMethod(0xccfa288, 0x6aea25c, (uintptr_t)deleteModels);
    replaceMethod(0xccfa298, 0x6aea294, (uintptr_t)stepModels);
    moveHeadset();
    auto view = std::make_shared<View>();
    view->surface = surface;
    mainSurface = (char *)surface;
    replaceVisible(mainSurface);
    view->methods = idle();
    view->initialSize();
    std::lock_guard<std::mutex> hold(viewGuard);
    mainView = view;
    return view;
}

// Tell the driver that this file recognized Studio.
__attribute__((constructor)) static void sayAdapted() {
    if (!strcmp(getprogname(), "ReniumEngine")) fputs("\nReniumAdapted\n", stderr);
}

// Studio's recovery timer has a distinct interval in prepare.sh. Let Qt forget
// the mapping if the timer is destroyed, even when Studio closes during a test.
struct QSignalMapper : QObject {
    void *data;
    explicit QSignalMapper(QObject *);
    void setMapping(QObject *, int);
    QObject *mapping(int) const;
};
static QSignalMapper *recovery;
constexpr int recoveryInterval = 301000;
extern void startTimer(QObject *, int) __asm__("__ZN6QTimer5startEi");
static void schedule(QObject *timer, int ms) {
    startTimer(timer, ms);
    if (ms != recoveryInterval || !pthread_main_np()) return;
    if (!recovery) recovery = new QSignalMapper((QObject *)QCoreApplication::self);
    recovery->setMapping(timer, 0);
}
__attribute__((used, section("__DATA,__interpose")))
static const struct { decltype(&startTimer) use, orig; } timers = { schedule, startTimer };

// Whether the place differs from its file. For each object that comes or goes
// and each property that changes, Studio asks whether the object is saved and
// marks the model. Its mark also counts moving about the editor, and leaves
// out attributes, Archivable and objects that move to where nothing is saved.
// Watch only Edit, even while the viewport is showing the client or server of
// a test.
static std::atomic<uint64_t> recoverAt;
static std::atomic<bool> afterEdit;
static std::atomic<bool> saveAsked, publishAsked; // by the host, and not over
static std::atomic<int> writing, copying; // any file, and copies alone
static std::string edited() { return std::string(getenv("HOME")) + "/edited"; }
static void differs(char *model, char *o, char *property, bool opening);
// Once a session of Team Create has begun, Studio puts a camera of its own in the place of the one
// there and makes it the current one, all in one go. Roblox never has that camera. Until when that
// is expected, and whether a camera is what the file says.
static std::atomic<uint64_t> cameraBy;
static std::atomic<bool> cameraFirst;
bool watchEdit(bool save, bool publish, bool joined) {
    auto view = currentView();
    if (!editModel && view && !view->device) borrowQuality(view.get(), Slider::Update);
    // Keep Edit for a recovery save while the view shows Solo or Run,
    // including the gap with no model as the test stops.
    auto shown = binding(view.get());
    if (shown && (!editModel || lacks("watchEdit") || !((int (*)(void *))(base + 0x497e820))(shown.get())))
        editModel = shown.get();
    watched = nullptr;
    recoverAt = firstEdit = copiedEdit = 0;
    if (joined) cameraBy = clockNow() + 10 * NSEC_PER_SEC;
    if (lacks("watchEdit")) return false;
    // What was changed until now is in no file yet.
    if (save || publish) rename(edited().c_str(), (edited() + "-saved").c_str());
    else unlink(edited().c_str());
    saveAsked = save && !lacks("writeSave");
    publishAsked = publish;
    auto model = (char *)editModel.load();
    watched = model;
    // Studio may already have converted the lighting or added services missing from the file.
    // Roblox never gets that from an editor in Team Create.
    // The setter called by markChanged stores the flag with release ordering.
    if (model && !save && !publish && !joined && ((std::atomic<bool> *)(model + at(0x497de54, 0x590)))->load())
        differs(model, providerOf(model), nullptr, true);
    return model;
}

// Studio copies the place with the model locked, seconds after a save was asked for if the place
// is big. The file has what changed until then. The host learns of it in case the save fails.
static void savesChanges(void *model, bool publish) {
    if (!(publish ? publishAsked.exchange(false) : saveAsked.load()) || model != editModel) return;
    rename(edited().c_str(), (edited() + "-saved").c_str());
    recoverAt = firstEdit = copiedEdit = 0;
    watched = (char *)model;
}

// The copy gave way, so its edits are in none.
static void copyAgain() {
    uint64_t since = copiedEdit.exchange(0);
    if (!since) return; // Studio only wanted to know whether there are any
    firstEdit = since;
    watched = nullptr;
    recoverAt = clockNow() + NSEC_PER_SEC / 2;
}

struct SaveEnd { uintptr_t fields[7]; };
extern "C" SaveEnd writeSave(void *saver, const char *request, void *progress) {
    struct Writing {
        bool recovery;
        ~Writing() {
            if (!recovery) saveAsked = false;
            else if (gaveWay) copyAgain();
            --writing;
            if (recovery) --copying, gaveWay = false;
        }
    } now{isRecovery(request)};
    ++writing;
    if (now.recovery) ++copying;
    auto result = ((decltype(&writeSave))(base + 0x1871034))(saver, request, progress);
    if (now.recovery && gaveWay) unneeded((char *)&result);
    return result;
}
// Studio refuses to save while it writes a file. Only a copy gets on without this thread: a save waits
// for it several times. Whether no file is at work any more.
extern "C" bool awaitCopy() {
    for (int i = 0; copying && i < 10000; i++) usleep(1000);
    return !writing;
}

// Studio sends a place to Roblox only with its own mark set. Besides what that leaves out, Studio
// clears it about a second after a session of Team Create has opened, also for what was changed
// before. For somebody who asked to save, or whose changes would go with the session.
void markChanged() {
    if (lacks("markChanged")) return;
    if (auto model = editModel.load()) ((void (*)(void *, bool))(base + 0x497de54))(model, true);
}

static char *classOf(const char *o) { return *(char **)(o + at(0x2fd4cb0, 0x18)); }
static const std::string &nameOf(const char *descriptor) { return **(const std::string *const *)(descriptor + 8); }

// A trail remembers the places its ends passed through even before a view
// asks Metal for its first frame. Keep the samples, not a renderer.
struct TrailPosition { float x, y, z; };
struct Ends {
    TrailPosition a, b;
    double when;
    bool first;
};
struct TrailPath {
    std::weak_ptr<void> owner;
    void *provider;
    bool on = false;
    double shown = 0;
    std::list<Ends> path;
};
static uintptr_t trailGuard = 1;
static std::map<char *, TrailPath> trails;

static void trailProvider(char *p, void *old, void *provider) {
    {
        StudioLock hold(trailGuard);
        if (provider) trails[p] = {*(std::weak_ptr<void> *)(p + 8), provider, false, 0, {}};
        else trails.erase(p);
    }
    ((void (*)(char *, void *, void *))(base + 0x2fdeff8))(p, old, provider);
}

static void trailEvent(char *p, void *event, void *args, void *to) {
    if (event == *(void **)(base + 0xc8269a0)) { // Trail:Clear()
        StudioLock hold(trailGuard);
        auto it = trails.find(p);
        if (it != trails.end()) {
            it->second.on = false;
            it->second.path.clear();
        }
    }
    ((void (*)(char *, void *, void *, void *))(base + 0x2fd9e10))(p, event, args, to);
}

static void noteTrails(void *model) {
    if (lacks("noteTrails")) return;
    StudioLock hold(trailGuard);
    if (trails.empty()) return;
    auto now = clock_gettime_nsec_np(CLOCK_MONOTONIC) * 1e-9;
    for (auto it = trails.begin(); it != trails.end();) {
        auto p = it->first;
        auto &t = it->second;
        if (t.owner.expired()) { it = trails.erase(it); continue; }
        ++it;
        if (t.provider != providerOf(model)) continue;
        auto up = parentOf(p);
        while (up && parentOf(up) != t.provider) up = parentOf(up);
        auto &path = t.path;
        if (!up || nameOf(classOf(up)) != "Workspace") {
            t.on = false;
            path.clear();
            continue;
        }
        bool on = p[at(0x560d2e0, 0x1e4)];
        auto life = std::min(20.f, *(float *)(p + at(0x560d2ec, 0x1c4)));
        while (path.size() > size_t(on) && path.front().when < now - life) path.pop_front();
        auto first = !std::exchange(t.on, false);
        if (!on) continue;
        // Let the same routine as a drawn TrailNode lock both attachments,
        // transform them, and reject invalid positions. It only borrows them.
        alignas(void *) char node[1024];
        node[at(0x560d69c, 0xcb)] = 0;
        auto fields = p + at(0x560d410, 0xb8);
        memcpy(node + at(0x560d588, 0x1a0), fields + at(0x87b598, 0xe8), 2 * sizeof(void *));
        memcpy(node + at(0x560d5b4, 0x1b0), fields + at(0x87b80c, 0xf8), 2 * sizeof(void *));
        ((void (*)(char *))(base + 0x560d558))(node);
        if (!node[at(0x560d69c, 0xcb)]) continue;
        t.on = true;
        Ends e{*(TrailPosition *)(node + at(0x560d5ec, 0x1c0)), *(TrailPosition *)(node + at(0x560d604, 0x1cc)), now, first};
        if (!first && !path.empty()) {
            auto &last = path.back();
            auto least = *(float *)(p + at(0x560d3e8, 0x1d8));
            auto moved = [least](TrailPosition a, TrailPosition b) {
                float x = b.x - a.x, y = b.y - a.y, z = b.z - a.z;
                float d = x * x + y * y + z * z;
                return d > 0 && d >= least * least;
            };
            if (!moved(last.a, e.a) && !moved(last.b, e.b)) continue;
            if (last.first || path.size() == 1) last.when = now;
        }
        path.push_back(e);
    }
}

struct TrailPoint {
    TrailPosition p;
    float left, distance, scale;
    unsigned strand;
};
static void catchTrail(char *node) {
    StudioLock hold(trailGuard);
    auto it = trails.find(*(char **)(node + at(0x560d2d4, 0xb8)));
    if (it == trails.end()) return;
    auto &t = it->second;
    auto now = clock_gettime_nsec_np(CLOCK_MONOTONIC) * 1e-9;
    auto since = std::exchange(t.shown, now);
    auto &points = *(std::vector<TrailPoint> *)(node + at(0x560d480, 0xd8));
    // Studio itself advances the trail by as much as 66 ms on this frame.
    constexpr double frame = .066;
    if (points.size() < 2 || (points.size() > 2 && now - since <= frame)) return;
    auto &on = node[at(0x560dad0, 0xcc)], &changed = node[at(0x560dadc, 0xcb)];
    auto &life = *(float *)(node + at(0x560e0a4, 0x1dc));
    auto &least = *(float *)(node + at(0x560dbec, 0x1d8));
    auto &strand = *(unsigned *)(node + at(0x560df98, 0xf0));
    auto &a = *(TrailPosition *)(node + at(0x560d5ec, 0x1c0));
    auto &b = *(TrailPosition *)(node + at(0x560d604, 0x1cc));
    auto old = std::make_tuple(on, changed, life, least, a, b);
    auto add = [&](TrailPosition begin, TrailPosition end, float left) {
        a = begin;
        b = end;
        life = left;
        changed = 1;
        ((void (*)(char *))(base + 0x560da80))(node);
    };
    bool first = points.size() == 2 || points.back().strand != points[points.size() - 3].strand;
    if (points.size() == 2) since = 0; // A new renderer has only the current pair.
    else for (auto &point : points) point.left -= now - since - frame;
    float full = life;
    on = 1;
    least = 0;
    for (auto &e : t.path) {
        if (e.when <= since || now - e.when > full) continue;
        float left = std::min<double>(full, full - (now - e.when) + frame);
        // Replace the initial pair at the current position with the first
        // one in the history. Let Studio add and join the rest itself.
        if (std::exchange(first, false)) {
            auto last = points.end() - 2;
            last[0].p = e.a;
            last[1].p = e.b;
            last[0].left = last[1].left = left;
        } else {
            if (e.first) { // A new strand after the trail was disabled.
                auto p = points.back();
                add(p.p, p.p, p.left);
                add(e.b, e.b, left);
                ++strand;
            }
            add(e.a, e.b, left);
        }
    }
    std::tie(on, changed, life, least, a, b) = old;
}

static void stepTrail(char *step) {
    catchTrail(step - at(0x560d7c8, 0xb0));
    ((void (*)(char *))(base + 0x560df2c))(step);
}

static void watchTrails() {
    if (lacks("watchTrails")) return;
    replaceMethod(0xc826b40, 0x2fdeff8, (uintptr_t)trailProvider);
    replaceMethod(0xc8269f8, 0x2fd9e10, (uintptr_t)trailEvent);
    replaceMethod(0xcc3f798, 0x560df2c, (uintptr_t)stepTrail);
}
// The file says what it was first, such as "Color of Part in Workspace in DataModel".
static void differs(char *model, char *o = nullptr, char *property = nullptr, bool opening = false) {
    uint64_t now = lastEdit = clockNow(), none = 0;
    // The dirty mark can predate the first edit. Tell the driver of one change
    // per step, also between writing a recovery copy and the next save.
    if (!opening && model == editModel && !reportedEdit.exchange(true)) {
        if (auto file = fopen((edited() + "-at").c_str(), "w")) fclose(file);
    }
    if (!watched.compare_exchange_strong(model, nullptr)) return;
    playCopy = Copy::Off;
    firstEdit.compare_exchange_strong(none, now);
    if (recoverAt.exchange(now + 5 * NSEC_PER_SEC)) return; // the edited file still stands after a recovery copy
    auto file = fopen(edited().c_str(), "w");
    if (!file) return;
    if (property) fprintf(file, "%s of ", nameOf(property).c_str());
    fputs(o ? nameOf(classOf(o)).c_str() : "Terrain", file);
    cameraFirst = o && nameOf(classOf(o)) == "Camera";
    while (o && (o = parentOf(o))) fprintf(file, " in %s", nameOf(classOf(o)).c_str());
    fclose(file);
}

static bool sessionCamera(char *model, char *property) {
    auto by = cameraBy.load();
    if (!by || model != editModel) return false;
    bool late = by < clockNow();
    if (!late && !(property && nameOf(property) == "CurrentCamera")) return false;
    cameraBy = 0;
    if (late) return false;
    if (cameraFirst.exchange(false) && !watched) {
        unlink(edited().c_str());
        unlink((edited() + "-at").c_str());
        reportedEdit = false;
        recoverAt = firstEdit = 0;
        watched = model;
    }
    return true;
}

// A quick manual save cancels the early copy. Before Play, request it immediately.
extern void timeout(QObject *) __asm__("__ZN6QTimer7timeoutENS_14QPrivateSignalE");
static void copyEdits(QObject *timer, bool ticks) {
    copiedEdit = firstEdit.exchange(0);
    afterEdit = true;
    recoverAt = UINT64_MAX;
    watched = (char *)editModel.load();
    // Studio would skip changes such as an attribute alone after a Save.
    markChanged();
    if (!ticks) {
        startTimer(timer, recoveryInterval);
        timeout(timer);
    }
}
// Whether the timer that is `ticking` has to wait for its next time.
extern "C" bool recoverWhenDue(uint64_t now, QObject *ticking, bool active) {
    if (active) lastActive = now;
    auto due = recoverAt.load();
    bool changed = due && !watched, early = changed && due <= now;
    // Studio refuses to write two files at once.
    if (!(early || (ticking && (changed || watched))) || writing || !recovery) return false;
    auto timer = recovery->mapping(0);
    bool ticks = timer == ticking;
    if (!timer || !(early || ticks)) return false;
    // Edits don't wait for that next time, and without any Studio would only look for some.
    if (copyWaits(now)) return ticks;
    copyBegan = overdue(now) ? 0 : now;
    if (changed) copyEdits(timer, ticks);
    return false;
}
static void testBegins();
void recoverBeforePlay(int clients) {
    testBegins();
    // A copy at work is wanted whole now. One that has just given way needs another.
    copyBegan = 0;
    for (int i = 0; copying && (gaveWay || (recoverAt && !watched)) && i < 10000; i++) usleep(1000);
    if (recoverAt && !watched) {
        // Load the scripts for Run or Solo while Studio saves the latest edit.
        if (!clients) readTestScripts();
        auto timer = recovery && !writing ? recovery->mapping(0) : nullptr;
        if (timer) copyEdits(timer, false);
    }
    requestedPlayers = clients;
    if (copyForPlay) playCopy = clients ? Copy::Off : Copy::Starting;
}

// A plugin can change Edit during Solo or Run. For that copy let the timer see
// Edit as stopped. Studio can still skip its regular scan during the test.
extern "C" int recoveryMode(void *studio) {
    return afterEdit ? 0 : ((decltype(&recoveryMode))(base + 0x25c3a4c))(studio);
}

// Studio serializes once to compare with the last recovery and again for
// the file. When an edit triggered this request, compare an empty string
// so Studio proceeds directly to the real write, as on Windows. For an
// ordinary save it doesn't even look at the first.
struct PlaceBytes { uintptr_t kind, value[35]; bool present; char rest[55]; };
extern "C" PlaceBytes comparePlace(void *saver, const char *request, void *progress) {
    if (!isRecovery(request) || afterEdit.exchange(false)) {
        PlaceBytes bytes{};
        bytes.kind = 1;
        bytes.present = true;
        return bytes;
    }
    return ((decltype(&comparePlace))(base + 0x186cb8c))(saver, request, progress);
}

// Save deletes this session's recovery files but the saver remembers their bytes.
// Undo can bring those bytes back. Skip the write only if a copy still exists.
extern "C" bool alreadyRecovered(const void *now, const void *last) {
    if (!((decltype(&alreadyRecovered))(base + 0x187219c))(now, last)) return false;
    auto path = std::string(getenv("HOME")) + "/Library/Application Support/Roblox/RobloxStudio/AutoSaves";
    auto dir = opendir(path.c_str());
    if (!dir) return false;
    bool found = false;
    while (auto file = readdir(dir)) {
        auto n = strrchr(file->d_name, '_');
        auto digits = n ? strspn(n + 1, "0123456789") : 0;
        if (!digits || strcmp(n + 1 + digits, ".rbxl")) continue;
        struct stat info;
        if (!fstatat(dirfd(dir), file->d_name, &info, AT_SYMLINK_NOFOLLOW) && S_ISREG(info.st_mode) && info.st_size) {
            found = true;
            break;
        }
    }
    closedir(dir);
    return found;
}

static bool isSaved(char *o) { return ((bool (*)(void *))(base + 0x2fd4ca0))(o); }

static uint16_t classFlags(const char *o) { return *(uint16_t *)(classOf(o) + at(0x2fd4cc8, 0x1c4)); }
static bool savedClass(const char *o) { return classFlags(o) & 8; }

static bool inFile(char *model, char *o, char *property, bool saved) {
    if (o == providerOf(model)) return false; // Save names the model after the file
    auto &name = nameOf(property);
    if (name == "IsAutoMigrated") return false; // Studio's own note, seconds after a place gets its number on Roblox
    if (name == "RulesSchemaVersion") return false; // Studio's too, with the rules in askSaved
    if (name == "UseNewLuauTypeSolver") return false; // the first analysis can finish after Save (see analyzeScripts)
    if (name == "Archivable") return savedClass(o) && parentOf(o) && isSaved(parentOf(o));
    if (!saved) return false;
    if (name == "CFrame" || name == "Focus") {
        auto world = ((void *(*)(void *))(base + 0x49859f0))(model + at(0x5479318, 0x2f8));
        if (o == cameraOf(world)) return false;
    }
    return name == "Attributes" ||
        (*(uint16_t *)(property + at(0x497fe98, 0xb2)) & 8 && !((bool (*)(void *))(*(void ***)property)[at(0x497fea4, 0x10) / 8])(property));
}

extern "C" bool askSaved(char *o, char *model, char *property) {
    bool saved = isSaved(o);
    if (sessionCamera(model, property)) return saved;
    if (watched != model && (model != editModel || (reportedEdit && copyTook < longCopy))) return saved;
    // Studio puts this value into the file it is saving.
    if (parentOf(o) && nameOf(classOf(o)) == "StringValue" && nameOf(classOf(parentOf(o))) == "InsertService") return saved;
    // Studio gives a place these itself, all in one go, once it gets the numbers of one on Roblox. No
    // script can make the outer one.
    static std::atomic<uint64_t> rulesCame;
    if (!property && nameOf(classOf(o)) == "AvatarRules") {
        rulesCame = clockNow();
        return saved;
    }
    if (parentOf(o) && nameOf(classOf(parentOf(o))) == "AvatarRules" && clockNow() - rulesCame < NSEC_PER_SEC / 10) return saved;
    // A service that something asked for first holds nothing yet. No script can make one.
    bool service = parentOf(o) == providerOf(model) && !(classFlags(o) & 0x10);
    if (property ? inFile(model, o, property, saved) : saved && !service) differs(model, o, property);
    return saved;
}

// Studio tells of a new parent. One that comes from outside the model was
// asked about above.
extern "C" void objectMoved(char *o, const void *property, char *from) {
    auto model = watched.load();
    if (!model && !reportedEdit) model = (char *)editModel.load();
    bool archivable = o[at(0x2fd64b0, 0xb4)] & 8;
    if (model && from && parentOf(o) && (isSaved(o) || (archivable && savedClass(o) && isSaved(from)))) {
        while (parentOf(from)) from = parentOf(from);
        if (from == providerOf(model)) differs(model, o);
    }
    ((void (*)(void *, const void *))(base + 0x2f6f048))(o, property);
}

extern "C" void terrainEdited(char *model) {
    ((void (*)(void *, bool))(base + 0x497de54))(model, true);
    differs(model);
}

static void emptySignals();

// Only the packaged fallback files, including the 16 MB CJK font. Give
// Studio its usual shared buffer and release the mapping with that buffer.
Object readFont(const char *path, size_t alignment) __asm__("_reniumReadFont");
__attribute__((used)) Object readFont(const char *path, size_t alignment) {
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    if (fd >= 0) {
        struct stat st;
        size_t size = fstat(fd, &st) == 0 ? st.st_size : 0;
        void *data = size ? mmap(nullptr, size, PROT_READ, MAP_PRIVATE, fd, 0) : MAP_FAILED;
        close(fd);
        if (data != MAP_FAILED) {
            using Buffer = Object (*)(void *, size_t, void (*)(void *, size_t));
            return ((Buffer)(base + 0x42e0e90))(data, size, [](void *p, size_t n) { munmap(p, n); });
        }
    }
    return ((decltype(&readFont))(base + 0x30f9d58))(path, alignment);
}

// Typesetter creates a HarfBuzz buffer on first use. Its destructor
// closes only the adjacent bidi object. Release both with Studio's code.
extern "C" void closeTextBuffers(void *bidi, char *typesetter) {
    ((void (*)(void *))(base + 0x88abab4))(*(void **)(typesetter + at(0x541ac4, 0x78))); // hb_buffer_destroy
    ((void (*)(void *))(base + 0x3884be4))(bidi);
}

static void measureText(void *typesetter, void *layout) {
    struct Size { float x, y; };
    using Measure = Size (*)(void *, void *, void *);
    (*(Measure **)typesetter)[at(0x6401bf4, 0x28) / 8](typesetter, layout, nullptr);
}

// Ordinary Studio's own UI has already used these fonts when local plugins
// first ask for TextBounds. Measure one missing glyph to load the fallback
// faces too, as GetTextSize is synchronous even on the first call.
static void loadEditorFonts(void *fonts, void *typesetter) {
    for (auto path : {"rbxasset://fonts/families/LegacyArimo.json", "rbxasset://fonts/families/BuilderSans.json"})
        ((void *(*)(void *, const char *, size_t))(base + 0x535200))(fonts, path, strlen(path));
    // TextService::GetTextSize uses this layout and the typesetter's sixth method.
    alignas(16) char layout[4096]{}; // it takes 816
    ((void *(*)(void *))(base + 0x53c1d4))(layout);
    ((void (*)(void *, const std::string &))(base + 0x53c94c))(layout, "語");
    measureText(typesetter, layout);
    ((void *(*)(void *))(base + 0x53c330))(layout);
}

// Steps for listeners alone. Studio raises RenderStepped and Heartbeat sixty
// times a second, also while nobody does anything, and code counts these steps
// or makes its waits out of them. A whole step wakes all of Studio's workers,
// so in a resting editor the main thread raises the two signals itself.
static double sinceStep(int i) {
    auto now = clock_gettime_nsec_np(CLOCK_MONOTONIC), last = std::exchange(steps.last[i], now);
    return last ? (now - last) / 1e9 : 1. / 60;
}

// Studio counts from its last whole step.
static double wholeStep(int i, double dt) {
    auto since = sinceStep(i);
    return std::exchange(steps.alone[i], false) ? std::min(dt, since) : dt;
}

// Whether somebody listens to one of a RunService's signals.
static bool heard(const char *service, std::initializer_list<int> signals) {
    return std::any_of(signals.begin(), signals.end(), [&](int at) {
        auto listeners = *(void *const *const *)(service + at);
        return listeners && listeners[1];
    });
}

static std::atomic<bool> dropping;
// Edit can return before the server has finished its close callbacks.
extern "C" bool testRemains() {
    {
        std::lock_guard<std::mutex> hold(childrenGuard);
        if (serverRunning()) return true;
    }
    std::lock_guard<std::mutex> hold(testsGuard);
    return closing || std::any_of(places.begin(), places.end(), [](auto &place) { return !place.self.expired(); });
}
// Once in every rest, with a step of the edited place.
static void dropPins(char *model) {
    if (lacks("dropPins")) return;
    std::unique_lock<std::mutex> hold(testsGuard);
    auto gone = [](auto &place) { return place.self.expired(); };
    auto kind = ((int (*)(void *))(base + 0x497e820))(model);
    if (kind == 1 || kind == 2) { // the client or the server of a test
        for (auto &place : places) if (place.model == model && !gone(place)) return;
        places.erase(std::remove_if(places.begin(), places.end(), gone), places.end());
        static uintptr_t next = 1;
        places.push_back({model, *(std::weak_ptr<void> *)(providerOf(model) + 8), next++});
        return;
    }
    if (model != editModel || !dropping || closing || !std::all_of(places.begin(), places.end(), gone)) return;
    places.clear();
    dropping = false;
    hold.unlock(); // what goes with the pins can wait for a task that wants to come in here
    letGo();
}

// What holds the interfaces that Studio draws in a place on the screen, and whether it draws those in the world.
struct Interfaces { std::vector<char *> holders; bool world = false; };
static bool interfacesOf(char *model, Interfaces &all) {
    auto place = providerOf(model);
    auto service = *((char **(*)(char *))(base + 0x1dfb60))(place);
    if (!service) return false;
    all.holders.push_back(*((char **(*)(char *))(base + 0x49e4b0))(place));
    all.world = !service[at(0x5452604, 0x45a)] && service[at(0x5452730, 0x30b)];
    if (!all.world) return true;
    auto players = ((char *(*)(char *))(base + 0x26a7f8))(place);
    auto player = players ? *(char **)(players + at(0x5452788, 0x128)) : nullptr;
    if (player && !((bool (*)(char *))(base + 0x4978d20))(player)) {
        all.holders.push_back(((char *(*)(char *))(base + 0x524a880))(player));
    } else {
        auto starter = *((char **(*)(char *))(base + 0x11d4fc4))(place);
        if (starter && starter[at(0x63dafc8, 0x1a6)]) all.holders.push_back(starter);
    }
    return true;
}
// Other kinds than a ScreenGui are drawn elsewhere.
static bool isDrawn(char *gui, const Interfaces &all) {
    if ((*(uintptr_t **)gui)[1] != base + 0x63e2170) return true;
    if (!gui[at(0x639ec00, 0x280)]) return false;
    for (auto o = gui; (o = parentOf(o));)
        if (std::count(all.holders.begin(), all.holders.end(), o)) return true;
    return false;
}

// PlayerGui's two hit tests read a tree that drawing would update once a
// frame. Keep doing that for the layers a game asks about, without Metal.
// What Studio doesn't draw is at no point: a player's interface for the server,
// or one that isn't enabled.
struct HitLayer {
    std::weak_ptr<char> layer;
    char *place;
    unsigned frames;
};
static std::mutex hitGuard;
static std::map<char *, HitLayer> hitLayers;

static Calls updatingHits;

// A layout change may run a script immediately. Updating again from that
// script would invalidate the list that Studio is still walking.
STUDIO_ENTRY(void, studioUpdateHits, (char *),
             "sub sp, sp, #0xe0\nstp x26, x25, [sp, #0x90]\n" RESUME(updatingLayer));
extern "C" void updateHits(char *layer) {
    ActiveCall active(updatingHits, (uintptr_t)__builtin_frame_address(0));
    studioUpdateHits(layer);
}

static void updateDrawn(const std::vector<char *> &layers, char *place) {
    auto v = currentView();
    auto model = v ? v->model.load() : nullptr;
    Interfaces all;
    if (model && place != providerOf(model)) return;
    bool known = model && !layers.empty() && interfacesOf((char *)model, all); // the first view has none at first
    for (auto layer : layers) if (!known || isDrawn(layer, all)) updateHits(layer);
}
extern "C" void hitLayer(char *layer) {
    bool first;
    char *place;
    {
        std::lock_guard<std::mutex> hold(hitGuard);
        auto &hit = hitLayers[layer];
        first = hit.layer.expired();
        if (first) {
            hit.layer = *(std::weak_ptr<char> *)(layer + 8);
            hit.place = layer;
            while (auto parent = parentOf(hit.place)) hit.place = parent;
        }
        hit.frames = 600; // About ten seconds after the last question.
        place = hit.place;
    }
    if (first && !updatingHits.here()) updateDrawn({layer}, place);
    ((void (*)(char *))(base + 0x638aff4))(layer);
}

static void stepHits(void *model) {
    if (lacks("stepHits")) return;
    std::vector<std::shared_ptr<char>> layers;
    {
        std::lock_guard<std::mutex> hold(hitGuard);
        for (auto it = hitLayers.begin(); it != hitLayers.end();) {
            auto &hit = it->second;
            if (hit.place == providerOf(model)) {
                if (auto layer = hit.layer.lock()) layers.push_back(std::move(layer));
                --hit.frames;
            }
            if (!hit.frames || hit.layer.expired()) it = hitLayers.erase(it);
            else ++it;
        }
    }
    std::vector<char *> now;
    for (auto &layer : layers) now.push_back(layer.get());
    updateDrawn(now, providerOf(model));
}

// What keys and gamepads have selected in an interface. When its parent hides the selected object, only the
// next drawn frame finds that out, and Studio then selects another one. So a frame that nobody draws asks
// the same of Studio, as in the Windows build (selection.rs).
static char *aboveIn(char *o, uintptr_t kind) {
    while ((o = parentOf(o)) && !isA(o, kind));
    return o;
}
static bool isA(const char *object, uintptr_t kind) {
    auto wanted = ((const char *(*)())kind)();
    auto number = [](const char *type, int at) { return (unsigned)*(const uint16_t *)(type + at); };
    // Every class has the number of its first descendant and how many there are.
    return number(classOf(object), at(0x6387db4, 0x1c0)) - number(wanted, at(0x6387db8, 0x1c0)) <= number(wanted, at(0x6387dbc, 0x1c2));
}
static void stepSelection(void *model) {
    if (lacks("stepSelection")) return;
    auto service = *((char **(*)(void *))(base + 0x1dfb60))(providerOf(model));
    auto object = service ? ((char *(*)(char *))(base + 0x63a9a18))(service) : nullptr;
    auto gui = object ? aboveIn(object, base + 0x72c804) : nullptr;
    if (!gui || !gui[at(0x639ec00, 0x280)]) return;
    auto above = aboveIn(gui, base + 0x695ca8);
    // Of an object that can be seen it would draw the frame around it, and there is nothing to draw on.
    if (above && !((bool (*)(char *, char *))(base + 0x63a94b8))(service, object))
        ((void (*)(char *, void *, char *))(base + 0x63a9708))(service, nullptr, above);
}

// Studio does some of what it does for an interface only as it draws that. In a frame that nobody draws it
// draws these on a canvas of ours, which only knows what Studio asks it there, as in the Windows build
// (slides.rs, boards.rs, surfaces.rs).
struct Spot { float x, y; };
struct Sight { void *planes; unsigned count, room; float own[6][4]; }; // what a camera sees, always in `own`
struct Canvas {
    const uintptr_t *methods;
    void *none[2];
    bool first, smooth; // whether a text on it is on a billboard
    void *more[61];
    char *fonts, *camera;
    const Sight *sight;
};
static_assert(offsetof(Canvas, smooth) == 0x19 && offsetof(Canvas, more) == 0x20, "");
__attribute__((naked)) static void canvasNothing() {
    __asm__("mov x0, #0\nmovi v0.2d, #0\nmovi v1.2d, #0\nmovi v2.2d, #0\nmovi v3.2d, #0\nret");
}
static char *canvasCamera(Canvas *canvas) { return canvas->camera; }
// If the camera sees a box between two corners, which lies at a turn and a place. Studio asks that of the box
// around it that is not turned.
static bool canvasSees(Canvas *canvas, const float (*corners)[3], const float *at) {
    float middle[3], half[3];
    for (int i = 0; i < 3; i++) {
        middle[i] = at[9 + i], half[i] = 0;
        for (int j = 0; j < 3; j++) {
            middle[i] += at[i * 3 + j] * (corners[0][j] + corners[1][j]) / 2;
            half[i] += std::abs(at[i * 3 + j]) * (corners[1][j] - corners[0][j]) / 2;
        }
    }
    auto sight = canvas->sight;
    return std::all_of(sight->own, sight->own + sight->count, [&](const float (&plane)[4]) {
        float reach = -plane[3];
        for (int i = 0; i < 3; i++) reach += plane[i] * middle[i] + std::abs(plane[i]) * half[i];
        return reach >= 0;
    });
}

// What Studio does between laying out a text that it is to draw and drawing its letters. That moves the text
// of a box so that the cursor shows.
struct Lines {
    float unit, high, color[4], at[2];
    Spot *places;
    uint32_t count, most;
    float own[6][2];
    uint64_t all;
    uint32_t letter[2];
    uint64_t more[8];
};
static_assert(offsetof(Lines, places) == 0x20 && offsetof(Lines, all) == 0x60, "");
static Spot scrollText(Canvas *canvas, char *layout, void *set, float scale);
static Spot canvasText(Canvas *canvas, void *, char *layout) {
    auto typesetter = ((void *(*)(void *))(base + 0x536fe0))(canvas->fonts);
    if (!typesetter) return {};
    auto methods = *(uintptr_t **)typesetter;
    ((void (*)(void *, char *))methods[at(0x52dd888, 0x30) / 8])(typesetter, layout);
    auto scale = ((float (*)(void *))methods[at(0x52dd978, 0x38) / 8])(typesetter);
    if (scale <= 0) return {};
    auto number = [&](int field) { return *(float *)(layout + field); };
    auto kind = [&](int field) { return *(unsigned *)(layout + field); };
    auto set = *(void **)(layout + at(0x5758dbc, 0x8));
    if (!set) { // One of Studio's switches decides if texts are set or drawn by their lines.
        std::vector<Spot> places(std::max(kind(at(0x577c898, 0xe0)), 6u));
        struct { void *none[2]; float scale; } by{{}, scale};
        Lines lines{1 / scale / (layout[at(0x577c74c, 0x2dc)] ? number(at(0x577c750, 0x2d8)) : 1)};
        lines.high = layout[at(0x577c764, 0x316)] ? ((float (*)(char *, int))(base + 0x53e8e8))(layout, 0) : number(at(0x577c7c8, 0x2e4));
        lines.places = places.data();
        lines.most = (uint32_t)places.size();
        ((void (*)(void *, char *, Lines *))(base + 0x577985c))(&by, layout, &lines);
        ((void (*)(void *, char *, Lines *))(base + 0x57794b0))(&by, layout, &lines);
        return {};
    }
    return scrollText(canvas, layout, set, scale);
}
static Spot scrollText(Canvas *canvas, char *layout, void *set, float scale) {
    // Older Studio drew shaped text directly, without scrolling it to the caret.
    auto scroll = base + 0x53dc34;
    if (!scroll) return {};
    auto number = [&](int field) { return *(float *)(layout + field); };
    auto kind = [&](int field) { return *(unsigned *)(layout + field); };
    struct Whole { int x, y; };
    struct Letters { void *first; size_t count; };
    struct Edges { float left, top, right, bottom; };
    struct Open { void *fonts, *lock; bool locked; };
    auto width = number(at(0x5758f34, 0x230)), height = number(at(0x5758f38, 0x234));
    // How much of the room is before the point.
    static const float before[] = {1, 0, .5}, above[] = {0, .5, 1};
    auto along = before[std::min(kind(at(0x5758f3c, 0x25c)), 2u)], down = above[std::min(kind(at(0x5758f64, 0x260)), 2u)];
    float fits = 1;
    if (layout[at(0x5758f88, 0x30e)] && layout[at(0x5758f94, 0x30f)] && width > 0 && height > 0) {
        auto whole = [&](float n) { return (int)std::lround(std::min(n * scale * 64, 2147483520.f)); };
        fits = ((float (*)(void *, Whole))(base + 0x38816b8))(set, {whole(width), whole(height)});
    }
    auto unit = fits / scale;
    auto size = ((Whole (*)(void *))(base + 0x386e378))(set);
    bool empty = !((Letters (*)(void *))(base + 0x386f6d0))(set).count;
    float wide = empty ? 0 : size.x / 64.f * unit, high = size.y / 64.f * unit;
    auto x = number(at(0x5758f2c, 0x228)) - (empty ? 0 : width * along), y = number(at(0x5758f30, 0x22c)) - high * down;
    float shown[4]{};
    auto selection = *(void **)(layout + at(0x5759148, 0x10));
    if (layout[at(0x5759114, 0x322)] && !layout[at(0x5759130, 0x316)] && (int)kind(at(0x575913c, 0x268)) >= 0 && selection) {
        auto method = [](void *object, int n) { return ((void *(*)(void *))(*(uintptr_t **)object)[n])(object); };
        auto source = *((void **(*)(void *))(base + 0x5284c))(canvas->fonts);
        if (!source) return {};
        source = method(source, 1); // one more owner
        auto open = ((Open (*)(void **))(base + 0x385d930))(&source);
        if (source) method(source, 2);
        auto edges = ((Edges (*)(void *, void *, Open *, float *))(base + 0x3877458))(set, selection, &open, &wide);
        if (open.locked) ((void (*)(void *))(base + 0x2f254cc))(open.lock);
        if (open.fonts) method(open.fonts, 2);
        wide *= unit;
        auto lefts = std::minmax({edges.left * unit + x, edges.right * unit + x});
        auto tops = std::minmax({edges.top * unit + y, edges.bottom * unit + y});
        shown[0] = lefts.first, shown[1] = tops.first, shown[2] = lefts.second, shown[3] = tops.second;
    }
    ((void (*)(char *, const float *, float, float))scroll)(layout, shown, wide, high);
    return {};
}
static const uintptr_t *canvasMethods() {
    static const auto all = [] {
        std::array<uintptr_t, 128> methods;
        methods.fill((uintptr_t)canvasNothing);
        methods[0] = (uintptr_t)canvasCamera;
        methods[at(0x632b1b0, 0x1c8) / 8] = (uintptr_t)canvasSees;
        methods[at(0x4464350, 0x1d0) / 8] = (uintptr_t)canvasText;
        return methods;
    }();
    return all.data();
}

// The text of a box that somebody writes in. Studio tells it how the box is turned and where the cursor is
// only as it draws the box, and moves it then so that the cursor shows. A click looks for its letter in the
// text as it was drawn.
static char *fontsFor(char *model);
static void drawBox(char *fonts, char *box) {
    auto layout = box + at(0x63bff40, 0x6d0);
    Canvas canvas{canvasMethods()};
    canvas.fonts = fonts;
    struct { Spot room; bool given; } none{};
    ((Spot (*)(char *, const void *, const void *, bool))(base + 0x63f5ba8))(box, &none, nullptr, false);
    canvas.smooth = layout[at(0x5758f94, 0x30f)];
    ((void (*)(char *, Canvas *))(base + 0x63c27b0))(box, &canvas);
}
struct Slid { std::weak_ptr<char> box; char *place; };
static std::mutex slidGuard;
static std::vector<Slid> slid; // the boxes with the cursor in the last frame
static void stepBoxes(char *model) {
    if (lacks("stepBoxes")) return;
    auto place = providerOf(model);
    std::vector<Held> boxes;
    // One for the game, one for Studio's own interfaces and so on, by name.
    if (auto tracker = ((char *(*)(char *))(base + 0xd3cbc0))(place))
        for (auto &one : *(std::map<std::string, char *> *)(tracker + at(0x58c69b8, 0x2a0))) {
            auto &box = *(Held *)(one.second + at(0x58c69cc, 0x30));
            if (box && isA(box.get(), base + 0x780b3c)) boxes.push_back(box);
        }
    auto now = boxes.size();
    {
        std::lock_guard<std::mutex> hold(slidGuard);
        for (auto it = slid.begin(); it != slid.end();) {
            if (it->place != place && !it->box.expired()) {
                ++it;
                continue;
            }
            // One that has lost the cursor is drawn once more, which moves its text back.
            auto box = it->place == place ? it->box.lock() : nullptr;
            if (box && std::find(boxes.begin(), boxes.end(), box) == boxes.end()) boxes.push_back(std::move(box));
            it = slid.erase(it);
        }
        for (size_t i = 0; i < now; i++) slid.push_back({boxes[i], place});
    }
    auto fonts = boxes.empty() ? nullptr : fontsFor(model);
    if (fonts) for (auto &box : boxes) drawBox(fonts, box.get());
}
// Studio looks for the letter at a point. A box without the cursor was not in our last frame.
static void readyBox(char *box) {
    auto layout = box + at(0x63bff40, 0x6d0);
    if (*(int *)(layout + at(0x575913c, 0x268)) >= 0) return;
    auto model = ((char *(*)(char *))(base + 0x49792d8))(box);
    auto fonts = model ? fontsFor(model) : nullptr;
    if (!fonts) return;
    drawBox(fonts, box);
    *(Spot *)(layout + at(0x57591d4, 0x27c)) = {};
}
extern "C" uintptr_t findLetter(char *layout, const void *point) { // in a text that is set
    readyBox(layout - at(0x63bff40, 0x6d0));
    return ((decltype(&findLetter))(base + 0x53dec0))(layout, point);
}
extern "C" uintptr_t seekLetter(char *box, const void *point) { // in the lines of a text
    readyBox(box);
    return ((decltype(&seekLetter))(base + 0x63f72fc))(box, point);
}

// Scaled text on a BillboardGui. Studio fits it without rounding the size of its letters, but the text hears
// of that only as Studio draws it, and again when it is drawn elsewhere. So a scaled text that somebody
// measures is noted, and the first frame in which Studio would draw it fits it that way. For those that
// nobody has measured yet the frames look through the billboards.
struct NotedText { std::weak_ptr<char> text; char *layout, *place; };
static std::mutex textsGuard;
static std::map<char *, NotedText> notedTexts;

static bool drawnBy(char *gui, uintptr_t method) {
    return (*(uintptr_t **)(gui + at(0x63876d0, 0xb8)))[at(0x62d9f60, 0x38) / 8] == method;
}
extern "C" Spot textSize(char *layout, char *text) {
    if (!lacks("stepInterfaces") && layout[at(0x5758f88, 0x30e)]) {
        auto gui = aboveIn(text, base + 0x72c804);
        if (gui && bool(layout[at(0x5758f94, 0x30f)]) != drawnBy(gui, base + 0x62ea5b4)) {
            auto place = text;
            while (auto parent = parentOf(place)) place = parent;
            std::lock_guard<std::mutex> hold(textsGuard);
            auto &noted = notedTexts[text];
            if (noted.text.expired()) noted = {heldOf(text), layout, place};
        }
    }
    return ((Spot (*)(char *))(base + 0x53d34c))(layout);
}
// If Studio would draw a text on a billboard now, or -1 where it would not draw it.
static int onBoard(char *text) {
    auto gui = aboveIn(text, base + 0x72c804);
    if (!gui || !gui[at(0x62ea448, 0x280)] || !((bool (*)(char *))(base + 0x639c50c))(text)) return -1;
    if (!drawnBy(gui, base + 0x62ea5b4)) return 0;
    if (!gui[at(0x62ea454, 0x552)] || *(void **)(gui + at(0x62ea460, 0x5a0))) return -1;
    if (auto from = *(char **)(gui + at(0x62ea4d8, 0x4b8))) { // PlayerToHideFrom
        // A character can leave the place between measuring its name and drawing it.
        auto model = ((char *(*)(char *))(base + 0x49792d8))(gui);
        if (!model || from == ((char *(*)(char *))(base + 0x4cfd0a0))(providerOf(model))) return -1;
    }
    struct Edges { float left, top, right, bottom; };
    auto room = ((Edges (*)(char *))(*(uintptr_t **)gui)[at(0x6386cc0, 0x410) / 8])(gui);
    auto part = text + at(0x63876d0, 0xb8);
    if (((bool (*)(char *, const Edges *))(*(uintptr_t **)part)[at(0x6386cf4, 0x20) / 8])(part, &room)) return 1;
    // The tree in which a script finds what is at a point has found objects without a width, too.
    struct Tree { char *objects; uint32_t count; };
    auto held = *(const Tree *const *const *)(gui + at(0x6387604, 0x2f8));
    if (auto tree = held ? *held : nullptr)
        for (uint32_t i = 0; i < tree->count; i++)
            if (*(char **)(tree->objects + i * 24) == text) return 1;
    return -1;
}
static void stepTexts(char *model, const std::vector<Held> &boards) {
    auto place = providerOf(model);
    std::vector<std::pair<Held, char *>> texts;
    {
        std::lock_guard<std::mutex> hold(textsGuard);
        for (auto it = notedTexts.begin(); it != notedTexts.end();) {
            auto &noted = it->second;
            auto text = noted.place == place ? noted.text.lock() : nullptr;
            if (!text && !noted.text.expired()) {
                ++it;
                continue;
            }
            if (text) texts.emplace_back(std::move(text), noted.layout);
            it = notedTexts.erase(it);
        }
    }
    auto noted = texts.size();
    static std::atomic<size_t> next;
    const size_t looks = 32; // how many a frame looks through, in turn
    auto from = next.fetch_add(looks);
    const auto label = base + 0x7a7678, button = base + 0x795178, box = base + 0x780b3c;
    std::vector<char *> inside;
    for (size_t i = 0; i < std::min(boards.size(), looks); i++) {
        inside.push_back(boards[(from + i) % boards.size()].get());
        while (!inside.empty()) {
            auto held = childrenOf(inside.back());
            inside.pop_back();
            if (held) for (auto &child : *held) {
                auto object = child.get();
                char *layout = nullptr;
                if (!object) continue;
                if (isA(object, label)) layout = object + at(0x63b8300, 0x6d0);
                else if (isA(object, button)) layout = object + at(0x63bc404, 0x958);
                else if (isA(object, box)) layout = object + at(0x63bff40, 0x6d0);
                if (layout && layout[at(0x5758f88, 0x30e)] && !layout[at(0x5758f94, 0x30f)]) texts.emplace_back(child, layout);
                inside.push_back(object);
            }
        }
    }
    if (texts.empty()) return;
    auto fonts = fontsFor(model);
    auto typesetter = fonts ? ((void *(*)(void *))(base + 0x536fe0))(fonts) : nullptr;
    for (size_t i = 0; i < texts.size(); i++) {
        auto text = texts[i].first.get();
        auto layout = texts[i].second;
        int board = typesetter ? onBoard(text) : -1;
        if (board < 0 && i < noted) {
            std::lock_guard<std::mutex> hold(textsGuard);
            notedTexts.emplace(text, NotedText{texts[i].first, layout, place});
        }
        if (board < 0 || !layout[at(0x5758f88, 0x30e)] || bool(layout[at(0x5758f94, 0x30f)]) == board) continue;
        layout[at(0x5758f94, 0x30f)] = board;
        layout[at(0x53cd3c, 0x31b)] = true; // it has to be fitted again
        ((void (*)(void *, char *))(*(uintptr_t **)typesetter)[at(0x52dd888, 0x30) / 8])(typesetter, layout);
    }
}

// A SurfaceGui is only laid out while Studio draws it: while it is enabled, in the view, turned to the camera
// and near enough. Without that a script never hears that its objects have new places or sizes, and finds none
// of them at a point.
static void drawObjects(char *gui, Canvas *canvas) {
    if (canvas->methods != canvasMethods()) ((decltype(&drawObjects))(base + 0x6385e88))(gui, canvas);
}
static void stepInterfaces(char *model) {
    if (lacks("stepInterfaces")) return;
    Interfaces all;
    if (!interfacesOf(model, all)) return;
    std::vector<Held> boards, surfaces;
    const auto offset = at(0x63876d0, 0xb8), draw = at(0x62d9f60, 0x38) / 8;
    const auto billboard = base + 0x62ea5b4, surface = base + 0x63f15f0;
    auto list = [&](char *holder, int field) {
        auto items = holder ? *(char **)(holder + field) : nullptr;
        if (!items) return;
        for (auto part : *(std::vector<char *> *)(items + at(0x62d9f40, 0x20))) {
            auto gui = part - offset;
            auto method = (*(uintptr_t **)part)[draw];
            bool board = method == billboard;
            // An AdGui is drawn by the same function as a SurfaceGui and needs a real canvas.
            if (!board && (method != surface || classOf(gui) != ((char *(*)())(base + 0x7756cc))())) continue;
            if (auto one = heldOf(gui)) (board ? boards : surfaces).push_back(std::move(one));
        }
    };
    // The lists of what is in the world, as Studio goes through them to draw it.
    auto world = ((char *(*)(char *))(base + 0x4975924))(model);
    auto held = at(0x63d7904, 0x150);
    for (auto holder : all.holders) list(holder, held);
    if (all.world) list(world, at(0x5239b00, 0x820));
    stepTexts(model, boards);
    auto camera = surfaces.empty() || !world ? nullptr : cameraOf(world);
    if (!camera) return;
    auto sight = ((Sight (*)(char *))(base + 0x50dc65c))(camera);
    Canvas canvas{canvasMethods()};
    canvas.camera = camera;
    canvas.sight = &sight;
    for (auto &gui : surfaces) ((void (*)(char *, Canvas *))(base + 0x63f1090))(gui.get(), &canvas);
}

// False if the next step has to be a whole one.
extern "C" bool lightStep() {
    if (lacks("lightStep")) return false;
    auto v = currentView();
    auto dm = binding(v.get());
    if (!dm || steps.model != dm.get()) return true;
    HoldModel held(dm.get());
    if (steps.model != dm.get() || v->model != dm.get()) return true;
    if (dropping) dropPins((char *)dm.get());
    auto service = steps.service;
    auto late = [](int i) { return clock_gettime_nsec_np(CLOCK_MONOTONIC) - steps.last[i] >= 8 * NSEC_PER_MSEC; };
    // PreRender, RenderStepped and their like, and BindToRenderStep, whose map
    // begins with its own end while it is empty.
    if (late(0) && (heard(service, {at(0x5189c0c, 0x308), at(0x5189c6c, 0x310), at(0x5189cd8, 0x2d0)}) || service[at(0x5189cec, 0x238)] ||
                    *(char **)(service + at(0x518a024, 0x130)) != service + at(0x518a028, 0x138))) {
        auto step = sinceStep(0);
        steps.alone[0] = true;
        ((void (*)(void *, double))(base + 0x5189ba4))(service, step);
    }
    if (late(1) && heard(service, {at(0x5186c74, 0x2d8)})) {
        auto step = sinceStep(1);
        steps.alone[1] = true;
        ((void (*)(void *, double))(base + 0x5186b8c))(service, step);
    }
    // A device can change between pictures, without a prepare to set the camera.
    if (v->screenChanged && v->screenChanged.exchange(false)) tell(v.get());
    noteTrails(dm.get());
    stepHits(dm.get());
    stepSelection(dm.get());
    stepBoxes((char *)dm.get());
    stepInterfaces((char *)dm.get());
    // A renderer kept after a previous load can also be asleep. Resume it
    // now, or the next preload waits until the renderer is due for release.
    if (!preloads(v.get()) && !recording(v.get())) return !needsDrawing;
    load(!mainDraws);
    return false;
}

// A little scheduling jitter across a physics tick boundary can turn two
// equal frames into a short and a long one. Keep the fraction for the next
// step. A missed frame or the end of the film settles it in real time.
static double frameSeconds(double dt, double &carry) {
    auto elapsed = dt + carry;
    auto step = fullRate && std::abs(elapsed - 1. / 60) < 1. / 120 ? 1. / 60 : std::max(elapsed, 0.);
    carry = elapsed - step;
    return step;
}

extern "C" void reniumPreRender(char *model, float dt) {
    if (model == editModel) reportedEdit = false;
    if (steps.model == model) dt = wholeStep(0, dt);
    auto v = currentView();
    // At either end of a resized picture the renderer would tell the interfaces
    // too late for a script listening for the camera's new size.
    if (v && v->model == model) {
        auto size = v->size.load();
        if (std::exchange(v->lastSize, size) != size || !v->real) tellInterfaces(v.get());
        if (fullRate) {
            auto now = clockNow();
            auto due = std::min<uint64_t>(std::max(v->nextRender, now), now + NSEC_PER_SEC / 480);
            v->nextRender = due + NSEC_PER_SEC / 60;
            if (due > now) usleep((due - now) / 1000);
        }
        dt = frameSeconds(dt, v->renderCarry);
    }
    ((void (*)(void *, float))(base + 0x5452ec0))(model, dt);
    if (v && !v->real && v->model == model) tellCamera(v.get());
    stepHits(model);
    stepSelection(model);
    stepBoxes(model);
    stepInterfaces(model);
}

// The part of our plugin that answers for Studio's asset window needs what
// Studio's own plugins may use. It proves itself with the driver's token to a
// function that refuses every plugin afterwards. Who a script is lies in the
// first 24 bytes of the running thread's context and what it may do at 0x28.
// Both lie in the script thread as well, for whenever it goes on. The code of
// a script has a limit of its own.
extern "C" void *ownRights(char *thread) {
    static const char *token = getenv("RENIUM_TOKEN");
    auto now = ((uint64_t *(*)(char *))(base + 0x47bad10))(thread);
    auto shown = ((const char *(*)(char *, int, size_t *))(base + 0x35fa3ac))(thread, 1, nullptr);
    if (token && shown && !strcmp(token, shown)) {
        const uint64_t elevated[3] = {6}; // ElevatedStudioPlugin
        auto own = *(char **)(thread + at(0x47bac6c, 0x10));
        auto rights = (uint64_t *)(own + at(0x47bac70, 0x80));
        memcpy(now, elevated, sizeof elevated);
        memcpy(own + at(0x46c9dcc, 0x58), elevated, sizeof elevated);
        *rights = ((uint64_t (*)(uint64_t, const void *))(base + 0x2f65f04))(*rights, elevated);
        now[at(0x47bada4, 0x28) / 8] = *rights;
        if (auto limit = ((uint64_t *(*)(char *))(base + 0x47bac08))(thread)) *limit |= *rights;
    }
    return now;
}

static char *fontsFor(char *model) {
    if (!((bool (*)())(base + 0x385da04))()) return nullptr;
    auto modules = *(uintptr_t *)(model + at(0x547566c, 0x240)) & ~uintptr_t(7);
    if (!modules || !((bool (*)(uintptr_t))(base + 0x6ab40))(modules)) return nullptr;
    return ((char *(*)(uintptr_t))(base + 0x6ab8c))(modules);
}

static void loadQueuedFonts(void *fonts) {
    // The renderer also works without the fast check for an empty queue.
    auto pending = (bool (*)(void *))(base + 0x537350);
    if (!pending || pending(fonts))
        ((void (*)(void *))(base + 0x537474))(fonts);
}

// GetTextBoundsAsync waits for the named face. Only measuring the text tells
// Studio which missing glyphs it needs from the fallback fonts.
extern "C" void textBounds(char *request, char *model, char *error) {
    auto fonts = error[at(0x64073a0, 0x18)] ? nullptr : fontsFor(model);
    if (auto t = fonts ? ((void *(*)(void *))(base + 0x536fe0))(fonts) : nullptr) {
        measureText(t, *(void **)(request + at(0x640741c, 0x20)));
        loadQueuedFonts(fonts);
        // A different request may already have started the load. Let the
        // DataModel resume this request on its next step until it finishes.
        auto state = *(char **)(fonts + at(0x5375b8, 0x10));
        if (*(unsigned *)(state + at(0x5375bc, 0x38)))
            return ((void (*)(void *, void *))(base + 0x64070ec))(request, error);
    }
    ((void (*)(void *, void *, void *))(base + 0x6407388))(request, model, error);
}

// Studio loads queued fonts during rendering. Heartbeat holds the same
// DataModel lock and also runs on a server or a model with no view.
static void stepFonts(char *model) {
    auto fonts = lacks("stepFonts") ? nullptr : fontsFor(model);
    if (!fonts) return;
    static std::once_flag first;
    if (auto t = ((void *(*)(void *))(base + 0x536fe0))(fonts))
        std::call_once(first, loadEditorFonts, fonts, t);
    loadQueuedFonts(fonts);
}
extern "C" double recordedPhysics(char *model, double dt, double duty) {
    auto v = currentView();
    if (v && v->model == model) dt = frameSeconds(dt, v->physicsCarry);
    return ((double (*)(void *, double, double))(base + 0x26a148))(model, dt, duty);
}
static void tidyHistory();
extern "C" void reniumHeartbeat(char *service, char *model, double dt) {
    auto v = currentView();
    if (v && v->model == model) {
        if (steps.model != model) {
            steps.service = service;
            steps.last[0] = steps.last[1] = 0;
            steps.alone[0] = steps.alone[1] = false;
            steps.model = model;
        }
        dt = wholeStep(1, dt);
        if (model == editModel && !v->device && steps.last[1] >= v->checkQuality) {
            v->checkQuality = steps.last[1] + NSEC_PER_SEC / 2;
            borrowQuality(v.get(), Slider::Update);
        }
    }
    ((void (*)(void *, double))(base + 0x5186b8c))(service, dt);
    preparePlace(model);
    dropPins(model);
    stepFonts(model);
    noteTrails(model);
    if (model == editModel) tidyHistory();
}

// Check the header in Studio's ReadOnlySharedBuffer without copying the
// download or decoding pixels. A successful download need not be an image.
static bool imageData(void *buffer) {
    if (!buffer) return false;
    auto methods = *(void ***)buffer;
    auto size = ((size_t (*)(void *))methods[at(0x8f088, 0x10) / 8])(buffer);
    auto bytes = ((const UInt8 *(*)(void *))methods[at(0x8f074, 0x18) / 8])(buffer);
    if (!size) return false;
    auto data = CFDataCreateWithBytesNoCopy(nullptr, bytes, size, kCFAllocatorNull);
    auto source = CGImageSourceCreateWithData(data, nullptr);
    bool valid = source && CGImageSourceGetCount(source);
    if (source) CFRelease(source);
    CFRelease(data);
    return valid;
}

// Unlike the texture manager, a direct fetch does not report failed images.
// Give Studio's reporter the same id without a second completion callback.
static void finishImage(char *request, char *result) {
    if (*(unsigned *)(result + at(0x83418, 0x20)) == 2) {
        uintptr_t failed[8]{};
        memcpy(failed + 4, request + at(0x834cc, 0x68), 4 * sizeof(uintptr_t));
        ((void (*)(void *, void *))(base + 0x8bfa4))(failed, result);
    }
    ((decltype(&finishImage))(base + 0x833f0))(request, result);
}

struct ContentId { uint16_t type; std::string name; };

// A Decal or ImageButton can share its texture with a bare asset ID, even in
// the same batch. An ImageLabel has its own cache.
static bool bareAsset(const ContentId &id, bool instance) {
    // The completion can carry Studio's URL instead of the original URI.
    auto query = id.name.find("?id=");
    auto number = !id.name.compare(0, 13, "rbxassetid://") ? 13 :
                  query != std::string::npos ? query + 4 : std::string::npos;
    if (number == std::string::npos) return false;
    auto asset = strtoull(id.name.c_str() + number, nullptr, 10);
    if (!asset) return false;
    static std::mutex guard;
    static std::set<uint64_t> requested;
    std::lock_guard<std::mutex> hold(guard);
    if (!instance) return !requested.count(asset);
    requested.insert(asset);
    return false;
}

template<bool bare> static void finishTexture(char *request, char *result) {
    auto &id = *(const ContentId *)(request + at(0x834cc, 0x68));
    if (*(unsigned *)(result + at(0x83418, 0x20)) == 1 &&
        ((bare && bareAsset(id, false)) || !imageData(*(void **)result))) {
        // The reply can belong to other requests too.
        struct { Object data, error; unsigned status; std::string url; } failed{{}, {}, 2, {}};
        if (bare) return ((decltype(&finishImage))(base + 0x833f0))(request, (char *)&failed);
        return finishImage(request, (char *)&failed);
    }
    finishImage(request, result);
}

// When queueTexture declines a texture, Studio immediately builds a callback
// on this thread. Keep its ownership operations.
enum class Preload { None, Id, Label, Bare };
static thread_local Preload preload;
struct Reply { decltype(&finishImage) invoke; uintptr_t copy, move, destroy; };
extern "C" void imageRequest(void *out, size_t size, size_t align, void *input, const Reply *methods, void *make) {
    auto how = std::exchange(preload, Preload::None);
    if (how != Preload::None) {
        static const Reply id{finishImage, methods->copy, methods->move, methods->destroy};
        static const Reply label{finishTexture<false>, methods->copy, methods->move, methods->destroy};
        static const Reply bare{finishTexture<true>, methods->copy, methods->move, methods->destroy};
        methods = how == Preload::Bare ? &bare : how == Preload::Label ? &label : &id;
    }
    ((decltype(&imageRequest))(base + 0x6dec))(out, size, align, input, methods, make);
}

// A visible label can already read IsLoaded in its preload callback. Let
// Metal draw it. A hidden label only needs the asset until the first draw.
static bool hiddenImage(char *image) {
    if (!parentOf(image)) return true;
    for (auto o = image; o; o = parentOf(o)) {
        auto &type = nameOf(classOf(o));
        if (type == "ImageLabel" || type == "Frame" || type == "ScrollingFrame" || type == "CanvasGroup")
            if (!o[at(0x6dbac8, 0x270) + at(0x6dbb20, 0xf5)]) return true;
    }
    return false;
}

static bool clientImage(void *provider, const std::weak_ptr<void> &origin, const ContentId &id,
                        bool label, int request, bool plugin) {
    if (lacks("clientImage")) return false;
    constexpr unsigned file = 3, assetId = 5, thumbnail = 11;
    auto image = origin.lock();
    if (id.type == file && !label) {
        auto &name = id.name;
        if (name.size() < 4 || strcasecmp(name.c_str() + name.size() - 4, ".png")) return false;
    } else {
        if (id.type != assetId && id.type != thumbnail) return false;
        // Decals and buttons share the renderer's result with subsequent
        // bare ids, including a failed decode. Labels have their own result.
        if (!label && (image || id.type == assetId)) return false;
    }
    if (plugin) {
        // A plugin can read a bundled PNG for a detached Decal without
        // starting a Metal renderer for the whole editor.
        auto edit = editModel.load();
        auto decal = (char *)image.get();
        if (!edit || parentOf((char *)provider) != providerOf(edit) ||
            !decal || parentOf(decal) || nameOf(classOf(decal)) != "Decal") return false;
    } else {
        if (image && !hiddenImage((char *)image.get())) return false;
        // RunService::IsClient finds the model above the provider even while
        // Solo still shows the editor. A server waits for its own texture manager.
        if (!((bool (*)(void *))(base + 0x497b090))(provider)) return false;
    }
    // Let the texture cache decide which repeated requests fire signals.
    // Anyone can also poll a new download without connecting to a signal.
    auto key = id;
    if (!((bool (*)(void *, ContentId &))(base + 0x61de0))(provider, key)) return false;
    auto lock = (char *)provider + at(0x76260, 0x240);
    ((void (*)(void *))(base + 0x2f24b14))(lock);
    auto signals = (char *)provider + at(0x76274, 0x218);
    bool watched = *(size_t *)(signals + at(0x2d54c, 0x18)) != 0;
    constexpr unsigned none = 2, loading = 3;
    bool fresh = ((unsigned (*)(void *, const ContentId &))(base + 0x76130))(provider, key) == none;
    ((void (*)(void *))(base + 0x2f24be8))(lock);
    if (watched) return false;
    if (fresh && id.type != file) {
        auto kind = ((uintptr_t (*)())(base + 0x5f778))();
        using Status = void (*)(void *, const ContentId &, uintptr_t, int, unsigned);
        ((Status)(base + 0x69154))(provider, key, kind, request, loading);
    }
    preload = label ? Preload::Label : Preload::Id;
    if (plugin) needSteps(100);
    return true;
}

// Without a frame due, use ContentProvider's own fetch path.
extern "C" bool queueTexture(void *provider, const std::weak_ptr<void> &origin, const ContentId &id,
                             void *callback, void *context, void *resume, void *pending,
                             const uintptr_t *kind, int *request, unsigned char fromInstance) {
    constexpr unsigned file = 3, assetId = 5, assetUrl = 7;
    constexpr unsigned gameScript = 2, coreScript = 3, plugin = 4, studioPlugin = 6;
    auto currentContext = (const unsigned *(*)())(base + 0x2f65f2c);
    if (!fromInstance && (id.type == assetId || id.type == assetUrl) && *kind == base + 0x5f778 &&
        !lacks("clientImage") && ((bool (*)(void *))(base + 0x497b090))(provider) &&
        bareAsset(id, !origin.expired())) {
        preload = Preload::Bare;
        return false;
    }
    if (*kind == base + 0x5f778 && rendererIdle()) {
        auto script = *currentContext();
        // The view selector preloads its bundled faces as Edit opens. Let
        // ContentProvider read them without drawing the whole place in Metal.
        if (script == studioPlugin && !fromInstance && id.type == file &&
            id.name.rfind("rbxasset://textures/ViewSelector/", 0) == 0) return false;
        if (fromInstance && id.type == assetId && script == coreScript) {
            auto image = origin.lock();
            if (image && !parentOf((char *)image.get())) return false;
        }
        bool local = script == plugin && id.type == file && !fromInstance;
        if ((script == gameScript || local) && clientImage(provider, origin, id, fromInstance, *request, local)) return false;
    }
    return ((decltype(&queueTexture))(base + 0x6a54c))(
        provider, origin, id, callback, context, resume, pending, kind, request, fromInstance);
}

// The last timer tick can still be reading the beta features when aboutToQuit
// destroys their provider. Drain it before teardown, leaving the report and
// its final flush to Studio.
static uintptr_t detailsLock = 1;
static bool detailsEnded;
// The four register pairs are at the top of the frame. Only its local storage varies.
STUDIO_ENTRY(void, studioRefreshDetails, (size_t),
             "stp x24, x23, [sp, #-64]!\nsub sp, sp, x0\n" RESUME(updatingDetails));
extern "C" void refreshDetails() {
    StudioLock hold(detailsLock);
    if (!detailsEnded) studioRefreshDetails(at(0x863bfb4, 0xf0) - 64);
}
static void endDetails() {
    StudioLock hold(detailsLock);
    detailsEnded = true;
}
extern "C" void aboutToQuit(void *service) {
    endDetails();
    ((decltype(&aboutToQuit))(base + 0x7346cac))(service);
}
extern "C" void saveFinalSettings() {
    endDetails(); // main can tear down the injectors itself if the signal did not.
    ((decltype(&saveFinalSettings))(base + 0x4645e10))();
}

// Each network rate read refreshes the same counters and rewrites their strings,
// even when parallel Actors ask for different rates.
static uintptr_t networkRates = 1;
extern "C" float networkRate(void *stats, const void *name) {
    StudioLock hold(networkRates);
    return ((decltype(&networkRate))(base + 0x4f3ff14))(stats, name);
}
extern "C" float physicsRate(void *stats, const void *name) {
    StudioLock hold(networkRates);
    return ((decltype(&physicsRate))(base + 0x4f401cc))(stats, name);
}

// A text control clears its dirty bit before publishing the new TextBounds
// and TextFits. Keep other Actors out of that measurement until both are ready.
STUDIO_ENTRY(Spot, studioMeasureControl, (void *, const void *, const void *, bool, uintptr_t, bool),
             "cbnz w5, 1f\nsub sp, sp, #0x60\nstp d11, d10, [sp, #0x10]\nbr x4\n"
             "1: stp d9, d8, [sp, #-0x40]!\nstp x22, x21, [sp, #0x10]\nbr x4");
extern "C" Spot measureControl(void *text, const void *room, const void *font, bool draw, uintptr_t resume, bool box) {
    if (!parallelEvents())
        return studioMeasureControl(text, room, font, draw, resume, box);
    struct Slot { uintptr_t lock = 1; };
    static std::array<Slot, 256> slots;
    StudioLock hold(slots[((uintptr_t)text >> 11) % slots.size()].lock);
    return studioMeasureControl(text, room, font, draw, resume, box);
}

// Parallel TextBounds reads can grow the same layer's list of weak references at once.
extern "C" void queueText(void *list, const void *item) {
    static std::mutex writer;
    std::lock_guard<std::mutex> hold(writer);
    ((decltype(&queueText))(base + 0xd2c68c))(list, item);
}

// A label can be laid out before Studio has drawn its layer.
extern "C" void markLayer(void *layer) {
    if (layer) ((void (*)(void *))(base + 0x4479044))(layer);
}

// Studio retires the automatic CPU buffers but keeps the fixed GPU ring.
// Here the writers are paused and Studio has just reset all frame markers.
// Return whole pages behind the reader, leaving even the last submission intact.
extern "C" void resetFrames() {
    ((void (*)())(base + 0x30a063c))();
    // A fixed ring only obeys the global writer pause.
    if (*(char *)(base + 0xd6c2239) != 1 || *(char *)(base + 0xd6c2238) != 2) return;
    auto buffers = (char *)(base + 0xcf13478);
    auto state = (char *)(base + 0xd453550);
    if (!buffers[at(0x30b6f80, 0x16)] || *(uint64_t *)(state + at(0x30b6de8, 0x38))) return;
    auto ring = *(char **)(state + at(0x30b6300, 0x165000) + at(0x30b6304, 0xc80));
    if (!ring || ring[at(0x30b6320, 0x56c)] || !*(unsigned *)(ring + at(0x30a0688, 0x38))) return;
    auto written = *(unsigned *)(ring + at(0x309f574, 8));
    auto read = *(unsigned *)(ring + at(0x309f588, 12));
    if (read > written || written >= *(unsigned *)(ring + at(0x309f578, 0x568)) ||
        written != *(unsigned *)(state + at(0x30a0664, 0x192000) + at(0x30a0668, 0x8dc))) return;
    auto data = *(uintptr_t *)ring;
    mach_vm_address_t begin = round_page(data);
    auto end = trunc_page(data + read * sizeof(uint64_t));
    if (data && end > begin)
        mach_vm_allocate(mach_task_self(), &begin, end - begin, VM_FLAGS_FIXED | VM_FLAGS_OVERWRITE);
}

// An in-process capture has no client to disconnect. At Stop ask the profiler
// to retire automatic buffers as it does on disconnect. It waits for writers
// and resizes at a frame boundary under its own recursive lock.
static void idleProfiler() {
    if (lacks("idleProfiler")) return;
    auto mutex = ((void *(*)())(base + 0x309d440))();
    ((void (*)(void *))(base + 0x2f25480))(mutex);
    auto buffers = (char *)(base + 0xcf13478);
    auto state = (char *)(base + 0xd453550);
    if (buffers[at(0x30b6f70, 0x14)] == 1 && !buffers[at(0x30b6f78, 0x15)] &&
        *(uint64_t *)buffers == *(uint64_t *)(buffers + 8) &&
        !*(int *)(state + at(0x30b6de0, 0x30)) && !*(uint64_t *)(state + at(0x30b6de8, 0x38)) &&
        !*(int *)(state + at(0x30b6df0, 0x44)) && !*(int *)(state + at(0x30b629c, 0xc4)) &&
        !*(void **)(base + 0xd21e460) && !((bool (*)())(base + 0x30aa544))())
        ((void (*)())(base + 0x30b6f48))();
    ((void (*)(void *))(base + 0x2f254cc))(mutex);
}

// Script calls can run on a worker under a model lock. Let the Qt thread
// create Metal, then deliver pending capture IDs at the next locked layout.
extern "C" bool drawWhenNeeded(bool idle) {
    // Consecutive tests can leave no idle period between models.
    if (backInEdit && backInEdit.exchange(false)) {
        idleProfiler();
        emptySignals();
    }
    if (needsDrawing)
        if (auto views = needsDrawing.exchange(0)) enableRenderer(views & Server);
    if (released && released.exchange(false)) {
        std::lock_guard<std::mutex> hold(renderers);
        auto v = currentView();
        if (v && !v->renderer) dropLayers();
    }
    // A minimized editor needs a final locked layout to release the device.
    if (!idle) return dropping = false;
    auto v = currentView();
    return v && (v->attach || (mainDraws && (rendererIdle() || clock_gettime_nsec_np(CLOCK_MONOTONIC) < loading)));
}
extern "C" void reniumCapture(void *signal, uint64_t *id) {
    std::shared_ptr<View> v;
    {
        std::lock_guard<std::mutex> hold(viewGuard);
        v = mainView.lock();
        if (v) {
            // A new renderer can take long on a busy Mac, whoever asked for it. What one still has from
            // earlier pictures is soon complete again.
            uint64_t now = clockNow(), made = mainDraws ? v->drawsSince.load() : now;
            if (v->captures.empty()) v->capturesUntil = std::max(now + NSEC_PER_SEC, made + 30 * NSEC_PER_SEC);
            v->captures.push_back(*id);
            ++picturesAsked;
            return load(!mainDraws);
        }
        load(false);
    }
    capture(signal, id);
}
static bool forPlugins(char *o) { return !lacks("forPlugins") && *(uintptr_t *)o == base + 0xc997400; }
namespace {
static char *pictureOf(char *image, bool label) {
    return image + (label ? at(0x63c55a0, 0x680) : at(0x63c4304, 0x908));
}
static bool drawn(char *picture) { return ((bool (*)(void *))(base + 0x62af420))(picture); }
// Just before the texture, Studio keeps the id it last tried to draw. It
// survives release and does not change while the image is hidden.
static const std::string &lastSource(char *picture) {
    return *(const std::string *)(picture + at(0x62af420, 0x40) - sizeof(std::string));
}
// Metal is about to drop all the textures. Keep only the answer for the
// images Studio drew, until the view can draw again. Called under the model lock.
static void rememberImages(Images &images, char *parent) {
    auto list = *(Object ***)(parent + at(0x2fd6770, 0x70));
    if (!list) return;
    for (auto child = list[0]; child != list[1]; child++) {
        auto o = (char *)child->get();
        auto &name = nameOf(classOf(o));
        bool label = name == "ImageLabel";
        if (label || name == "ImageButton") {
            auto picture = pictureOf(o, label);
            if (drawn(picture)) images[o] = {*child, lastSource(picture)};
        }
        rememberImages(images, o);
    }
}
}
extern "C" bool reniumImageLoaded(char *image, bool label) {
    auto picture = pictureOf(image, label);
    if (drawn(picture)) {
        // Keep drawing while a script polls. A stopped view misses image
        // changes, and dropping Metal makes the next read false again.
        load(false);
        return true;
    }
    // Nobody sees the panels in RobloxPluginGuiService, and no place opens
    // before Studio's own dialog has its spinner or has polled for a second.
    auto top = image;
    while (auto parent = parentOf(top)) {
        if (forPlugins(parent)) return true;
        top = parent;
    }
    if (top != image && !needsDrawing && currentView()) load(!mainDraws);
    std::lock_guard<std::mutex> hold(imageLock);
    for (auto &images : lastImages) {
        auto it = images.find(image);
        if (it == images.end()) continue;
        if (!it->second.image.expired() && it->second.source == lastSource(picture)) return true;
        images.erase(it);
    }
    return false;
}

// A script that hears of a WorldModel on its way into the place can take it out
// again at once. Studio then still listed it with the worlds to step, and ended.
extern "C" void *worldStays(void *services, void *world) {
    if (!((void *(*)(void *))(base + 0x49792d8))(world)) return nullptr;
    return ((void *(*)(void *))(base + 0x1c7728))(services); // where they have the Workspace
}
// An open script that comes back to a place where a copy has its GUID by then gets another document,
// with the text of the one before. Studio freed that before it read the text: some of the script was lost.
extern "C" void nextDocument(void *editor, const std::string &address, const std::string &text) {
    auto copy = text;
    ((void (*)(void *, const std::string &, const std::string &))(base + 0x81c2728))(editor, address, copy);
}
// A spawn location can leave a place that is closing after the service that lists them.
extern "C" void leaveSpawner(char *spawns, void *spawn) {
    if (spawns != (char *)(uintptr_t)at(0x3614bc, 0xd0)) ((void (*)(char *, void *))(base + 0x361778))(spawns, spawn);
}
// ScriptProfilerService's two other calls for a client refuse one that is no player.
extern "C" int profiledPlayer(void *player) {
    if (!player) ((void (*)(const char *, ...))(base + 0x42deba8))("First argument to ScriptProfilerClientRequestData must be a valid Player");
    return ((int (*)(void *))(base + 0x59d043c))(player);
}
// ArePartsTouchingOthers tries the shapes of two parts, and the terrain has none. Each
// other part near it can be asked for the terrain instead. 1 is such a part that touches it.
extern "C" void *pairTried(void *world, char *part, char *other, int checks, float inside) {
    auto terrain = [](char *p) { return p[at(0x2182f0, 0x1bf)] == 5; };
    if (terrain(part)) return (void *)((bool (*)(void *, char *, float))(base + 0x217ff0))(world, other, inside);
    if (terrain(other)) return nullptr;
    return ((void *(*)(void *, char *, char *, int))(base + 0x218280))(world, part, other, checks);
}
// As in spare.rs. Studio works out how air flows around the parts on a list, and asks for that whenever
// a part becomes the only one there. The last run can still be at work then, and each takes a part
// without a look whether the other left one. Only one goes through a list at a time, and looks once more
// behind its end.
extern "C" void airWorkedOut(char *handler) {
    static std::mutex guard;
    static std::vector<char *> runs;
    struct Run {
        char *of;
        ~Run() {
            std::lock_guard<std::mutex> hold(guard);
            runs.erase(std::find(runs.begin(), runs.end(), of));
        }
    };
    while (*(std::atomic<size_t> *)(handler + at(0x1d7dd70, 0x330))) { // how many are on the list
        {
            std::lock_guard<std::mutex> hold(guard);
            if (std::find(runs.begin(), runs.end(), handler) != runs.end()) return;
            runs.push_back(handler);
        }
        Run run{handler};
        ((void (*)(char *))(base + 0x1d7d620))(handler);
    }
}
// A server that starts counts the flags it sends to its players, and then lists them. Studio holds the
// table's lock for the list but not for the count, which met a flag that a script was just defining.
extern "C" int countFlags(char *flags, int kind) {
    StudioLock hold(*(uintptr_t *)(flags + at(0x42c1f80, 0x28)));
    return ((decltype(&countFlags))(base + 0x42c0b5c))(flags, kind);
}

// As in forget.rs, Studio's disconnect handlers miss a subscription in
// each breakpoint manager. Erase it alongside the ones they already drop.
using Erase = bool (*)(void *, const Object &);
extern "C" bool removeBreakpoint(char *list, const Object &connection) {
    auto erase = (Erase)(base + 0x1397060);
    // The one between those that Studio drops it from just before.
    erase(list - (at(0x7ab42ac, 0x298) - at(0x7ab4270, 0x248)) / 2, connection);
    return erase(list, connection);
}
extern "C" bool removeShown(char *list, const Object &connection) {
    auto erase = (Erase)(base + 0x1397060);
    if (auto other = *(void **)(list - at(0x7a30090, 0x180) + at(0x7a2adfc, 0x1d0))) erase(other, connection);
    return erase(list, connection);
}

// ScriptCloneWatcher clears the value but leaves a shared connection as
// the map key. Use Studio's tree removal and destructor on that node alone.
extern "C" void removeClone(char *watcher, const Object &connection) {
    ((void (*)(void *, const Object &))(base + 0x7ac2044))(watcher, connection);
    auto tree = (uintptr_t *)(watcher + at(0x7ac1f44, 0x108));
    auto node = (uintptr_t *)tree[1];
    auto key = (uintptr_t)connection.get();
    while (node && node[4] != key) node = (uintptr_t *)node[node[4] < key];
    if (!node) return;
    ((void *(*)(void *, void *))(base + 0x50ec8))(tree, node);
    node[0] = node[1] = 0;
    ((void (*)(void *, void *))(base + 0x7aeeaf0))(tree, node);
}

// In Studio's libc++ the second counter in the control block excludes the
// implicit weak reference. Each object owns one through weak_from_this.
static long weakCount(const Object &object) {
    long *control;
    memcpy(&control, (const char *)&object + sizeof(void *), sizeof(control));
    return control ? __atomic_load_n(control + 2, __ATOMIC_ACQUIRE) : 0;
}

// Studio's child signal (2) has a tree of subscriptions keyed by weak object.
// Check it under the same lock as the sender. If busy, send as usual.
static bool watchingChildren(char *proxy) {
    auto model = *(char **)(proxy + at(0x83e31a4, 0x20));
    auto &signals = *(std::unordered_map<int, Object> *)(model + at(0x83e31c0, 0x40));
    auto signal = signals.find(2);
    if (signal == signals.end()) return false;
    auto tree = (char *)signal->second.get();
    auto lock = tree + at(0x83e12fc, 0x10);
    if (!((bool (*)(void *))(base + 0x2f24914))(lock)) return true;
    auto find = (char *(*)(char *, char *))(base + 0x83c8ac8);
    auto node = find(tree + at(0x83e1308, 0x30), proxy + at(0x83e31f4, 0x10));
    bool heard = node != tree + at(0x83e1318, 0x38) && *(void **)(node + at(0x83e1374, 0x40));
    ((void (*)(void *))(base + 0x2f24be8))(lock);
    return heard;
}

// For each child arriving in Play, Studio would copy every property for Explorer.
// Its first request for children reads them all from the place. Until then only a
// listener or a child with a proxy of its own needs to hear about a new parent.
__attribute__((used)) static Object parentProxy(void *, const char *) __asm__("_parentProxy");
static Object parentProxy(void *owner, const char *message) {
    auto find = (Object (*)(void *, const char *))(base + 0x83c0780);
    auto parent = find(owner, message);
    auto proxy = (char *)parent.get();
    if (proxy && *(int *)(proxy + at(0x83e3340, 0xd0)) != 1 && !watchingChildren(proxy) &&
        !find(owner, message + at(0x83e3198, 0x10))) return {};
    return parent;
}

// A disconnected debugger can already be gone when Studio reports that
// it was unparented. Let the usual handler run first. If only the map and
// this lookup hold its childless proxy, take Studio's destruction path too.
extern "C" void removed(void *owner, const char *message) {
    ((void (*)(void *, const char *))(base + 0x83c12c4))(owner, message);
    using Weak = std::weak_ptr<void>;
    auto &key = *(const Weak *)(message + at(0x83c13b0, 0x10));
    if (message[at(0x83c1328, 0x20)] || !key.expired()) return;
    auto proxy = ((Object (*)(void *, const Weak &))(base + 0x83c0780))(owner, key);
    if (proxy && !weakCount(proxy) && proxy.use_count() == 2 &&
        !*(size_t *)((char *)proxy.get() + at(0x83e3378, 0xc8)))
        ((void (*)(void *, const Weak &))(base + 0x83c0e34))(owner, key);
}

// The status indicator outlives each test. Keep Qt's connection handle so
// the next registration or idle period can retire callbacks whose queue is gone.
extern "C" void indicator(QMetaObject::Connection *link, const char *owner) {
    static std::mutex guard;
    static std::list<std::pair<std::weak_ptr<void>, QMetaObject::Connection>> links;
    decltype(links) retired;
    {
        std::lock_guard<std::mutex> hold(guard);
        for (auto it = links.begin(); it != links.end();) {
            auto item = it++;
            if (item->first.expired()) retired.splice(retired.end(), links, item);
        }
        if (link && link->handle) links.emplace_back(*(const std::weak_ptr<void> *)(owner + at(0x15c1d9c, 0x338) - 8), *link);
    }
    if (link) link->~Connection();
    for (auto &item : retired) QObject::disconnect(item.second);
}

// Each side of a debugger stream owns the pair. Publish only complete
// pairs and break old cycles only if no outside reference can reach them.
static void collectStreams(char *stream) {
    static std::mutex guard;
    static std::vector<std::weak_ptr<void>> pairs;
    std::vector<std::weak_ptr<void>> previous;
    {
        std::lock_guard<std::mutex> hold(guard);
        previous.swap(pairs);
        if (stream) pairs.push_back(*(std::weak_ptr<void> *)(stream + 8));
    }
    for (auto &weak : previous) {
        auto owner = weak.lock();
        if (!owner) continue;
        auto old = (Object *)((char *)owner.get() + at(0x44bd384, 0x68));
        // Our weak reference and temporary lock, plus the cycle itself.
        if (weakCount(owner) == 2 && weakCount(old[0]) == 1 && weakCount(old[1]) == 1 &&
            owner.use_count() == 3 && old[0].use_count() == 1 && old[1].use_count() == 1) {
            old[0].reset();
            old[1].reset();
        } else {
            std::lock_guard<std::mutex> hold(guard);
            pairs.push_back(weak);
        }
    }
}

extern "C" Object *openSide(char *stream) {
    auto side = (Object *(*)(char *))(base + 0x44bd53c);
    auto ends = (Object *)(stream + at(0x44bd384, 0x68));
    if (*(uintptr_t *)stream != base + 0xcb83288 || !ends[0] || ends[1]) return side(stream);
    auto result = side(stream);
    if (ends[1]) collectStreams(stream);
    return result;
}

// A stopped Game leaves its EngineContext alive for late callers. Let
// Studio clear its modules first, then return the empty table's storage
// to its allocator and leave the table in its initial state.
extern "C" void clearModules(void *table) {
    struct Modules { unsigned count, capacity, mask, shift; void *allocator, *index, *rows; };
    ((void (*)(void *))(base + 0x2f7f818))(table);
    auto &modules = *(Modules *)table;
    auto old = std::exchange(modules, Modules{0, 0, 0, 0, modules.allocator, nullptr, nullptr});
    ((void (*)(Modules *))(base + 0x2f7eeb4))(&old);
}

// RapidJSON's default ArenaAllocator has no arena. It grows the stack
// on Studio's heap, but the writer only deletes the allocator.
struct JsonStack {
    void **allocator, **owned;
    void *data;
    void release() {
        if (owned && allocator == owned && !*owned)
            ((void (*)(void *))(base + 0x42d769c))(std::exchange(data, nullptr));
    }
};
extern "C" void closeJsonWriter(char *writer, void (*destroy)(void *)) {
    if ((uintptr_t)destroy == base + 0x42f4284 || (uintptr_t)destroy == base + 0x42f29bc)
        ((JsonStack *)(writer + at(0x42eb830, 0x18)))->release();
    destroy(writer);
}

// LocalStorage's output can outgrow its 512 KiB arena. Each growth then
// leaves another heap block behind. Let RapidJSON grow just this stack
// with realloc from the start and release it after the write, even on error.
extern "C" JsonStack **storageJson(JsonStack **writer, void *arena, int pretty) {
    ((decltype(&storageJson))(base + 0x42eb700))(writer, arena, pretty);
    (*writer)->allocator = nullptr;
    return writer;
}
extern "C" JsonStack **closeStorageJson(JsonStack **writer) {
    (*writer)->release();
    return ((decltype(&closeStorageJson))(base + 0x42eb8c4))(writer);
}

// The dialog transfers its items to QListWidget but keeps the temporary
// pointer list. Release only the list and its storage after the loop.
extern "C" void dropItemList(Widgets *items) {
    items->~Widgets();
    ((void (*)(void *))(base + 0x42d769c))(items);
}

// The text view calls resizeEvent directly. Qt borrows the event for
// that call. Studio allocated it and has no corresponding delete.
extern void destroyResize(void *) __asm__("__ZN12QResizeEventD1Ev");
extern "C" void resizeText(void *view, void *event, void (*resize)(void *, void *)) {
    resize(view, event);
    destroyResize(event);
    ((void (*)(void *))(base + 0x42d769c))(event);
}

// Each GridSizeContextProvider registers the same captureless SaveGridSize
// task on the shared model manager. A zero limit keeps it for every model.
struct GridTask {
    std::string name;
    std::array<uintptr_t, 4> run;
    uint64_t phase;
    unsigned calls, limit;
    std::array<uintptr_t, 4> enabled;
};
extern "C" void gridTask(char *manager, GridTask *task, void (*add)(char *, GridTask *)) {
    if ((uintptr_t)add == base + 0x2594c7c && !task->limit) {
        struct Tasks { GridTask *first, *end; };
        auto tasks = *(Tasks **)(manager + at(0x2594c88, 0x380));
        for (auto row = tasks->first; row != tasks->end; ++row)
            if (!row->limit && row->phase == task->phase && row->name == task->name &&
                row->run == task->run && row->enabled == task->enabled) return;
    }
    add(manager, task);
}

// Bind holds MemStorageGuard. Fire owns a copy of the signal until its
// last listener returns. Only erase rows with neither that owner nor a
// weak observer, a connection, a pending delivery or a linked listener.
static void emptySignals() {
    if (lacks("emptySignals")) return;
    if (!currentView()) return;
    auto store = ((Object (*)(const std::string &))(base + 0xecd84))("");
    if (!store || !((bool (*)(void *))(base + 0x2f24914))(store.get())) return;
    auto storage = (char *)store.get();
    auto table = storage + at(0xecdf4, 0x80);
    struct Node { Node *next; uintptr_t hash; char key[24]; Object signal; };
    for (auto node = *(Node **)(table + 16); node;) {
        auto row = node;
        node = node->next;
        auto &signal = row->signal;
        if (!signal || signal.use_count() != 1 || weakCount(signal)) continue;
        struct Slots { unsigned strong, weak; void *first; };
        auto slots = *(Slots **)signal.get();
        if (slots && __atomic_load_n(&slots->strong, __ATOMIC_ACQUIRE) == 1 &&
            __atomic_load_n(&slots->weak, __ATOMIC_ACQUIRE) == 1 &&
            !__atomic_load_n(&slots->first, __ATOMIC_ACQUIRE)) {
            // Studio consumes the message but leaves its header. A new
            // subscriber replays the pair only if the message still exists.
            if (!((void *(*)(void *, const void *))(base + 0x2d528))(storage + 8, row->key))
                ((size_t (*)(void *, const void *))(base + 0xef4ac))(storage + at(0xece00, 0x30), row->key);
            struct Entry { void *node, *owner; bool initialized; };
            auto entry = ((Entry (*)(void *, Node *))(base + 0x42330))(table, row);
            ((void (*)(Entry *, void *))(base + 0x2df18))(&entry, nullptr);
        }
    }
    ((void (*)(void *))(base + 0x2f24be8))(store.get());
}

extern "C" void retireTests() {
    indicator(nullptr, nullptr);
    collectStreams(nullptr);
    emptySignals();
    dropping = true;
}

// The ribbon, each toolbar button and each plugin action keep per-model state. These
// insertion paths run with Studio's map locks held. Reuse an expired key
// only in a packed table, leaving each index rebuild to its original owner.
template<class T> struct States {
    unsigned count, capacity, mask, shift;
    void *storage;
    unsigned *index;
    T *rows;

    template<class Test> T *available(unsigned id, Test stale) {
        if (!id || !count || index[(1u << shift) + 1] != count) return nullptr;
        T *slot = nullptr;
        for (unsigned i = 0; i < count; ++i) {
            if (rows[i].id == id) return nullptr;
            if (!slot && stale(rows[i])) slot = &rows[i];
        }
        return slot;
    }
};
struct ModelState { unsigned id; std::weak_ptr<void> owner; };
struct ButtonState { unsigned id; char flags[12], labels[2][24]; };
struct ActionState { unsigned id; char flags[12], labels[3][24], more[8]; };

static std::atomic<unsigned> retired[32];
static bool gone(unsigned id) { return id && retired[id % 32] == id; }

// Qt 5's queued slot. The ribbon QObject owns delivery, so destruction
// of the host discards the call. A new registration can reclaim the ID.
struct Removal {
    int refs;
    void (*invoke)(int, Removal *, QObject *, void **, bool *);
    unsigned id;
};
extern bool enqueue(QObject *, Removal *, int, void *)
    __asm__("__ZN11QMetaObject16invokeMethodImplEP7QObjectPN9QtPrivate15QSlotObjectBaseEN2Qt14ConnectionTypeEPv");
static void removeModel(int op, Removal *slot, QObject *host, void **, bool *) {
    if (op == 0) delete slot;
    else if (op == 1 && gone(slot->id))
        ((void (*)(QObject *, unsigned))(base + 0x2a1ff98))(host, slot->id);
}

extern "C" uint64_t registerModel(States<ModelState> *map, const unsigned *id) {
    if (gone(*id)) retired[*id % 32] = 0;
    auto old = map->available(*id, [](const ModelState &row) {
        std::weak_ptr<void> empty;
        return row.id && row.owner.expired() && (row.owner.owner_before(empty) || empty.owner_before(row.owner));
    });
    if (old) {
        retired[old->id % 32] = old->id;
        enqueue((QObject *)((char *)map - at(0x2a203b8, 0x3a0)), new Removal{1, removeModel, old->id}, 2, nullptr);
        old->id = *id;
        ((void (*)(void *))(base + 0x2586a84))(map);
    }
    // The setter replaces the old weak pointer and releases its control block.
    return ((decltype(&registerModel))(base + 0x2586620))(map, id);
}

extern "C" uint64_t buttonState(States<ButtonState> *map, const unsigned *id) {
    auto old = map->available(*id, [](const ButtonState &row) { return gone(row.id); });
    if (old) {
        for (auto &label : old->labels) ((void (*)(void *))(base + 0x1471c))(label);
        ((void *(*)(void *))(base + 0x8556160))(old); // default flags and both labels
        old->id = *id;
        ((void (*)(void *))(base + 0x8555ff4))(map);
    }
    return ((decltype(&buttonState))(base + 0x8555b08))(map, id);
}

extern "C" uint64_t actionState(States<ActionState> *map, const unsigned *id) {
    auto old = map->available(*id, [](const ActionState &row) { return gone(row.id); });
    if (old) {
        for (auto &label : old->labels) ((void (*)(void *))(base + 0x1471c))(label);
        *old = {*id, {0, 0, 0, 0, 1, 0, 1}}; // what Studio starts one with
        ((void (*)(void *))(base + 0x8550800))(map);
    }
    return ((decltype(&actionState))(base + 0x855026c))(map, id);
}

// Studio goes down a tree of instances by calls in calls, which some hundred levels were enough to
// fill the 256 KiB stack of a task with. Below each of its stacks lie 63 times as much that
// Studio does not know of. The pages come as they are used.
static size_t roomBelow(size_t stack) { return lacks("mapStack") ? 0 : 63 * (stack + vm_page_size); }
static void clearBelow(uintptr_t bottom, size_t stack) {
    auto room = roomBelow(stack);
    char used;
    mach_vm_address_t start = bottom - room;
    if (room && !mincore((void *)(bottom - vm_page_size), vm_page_size, &used) && used)
        mach_vm_allocate(mach_task_self(), &start, room, VM_FLAGS_FIXED | VM_FLAGS_OVERWRITE);
}

// A finished task leaves its 256 KiB stack in Studio's free list as deep as
// it ever got. The next task has taken over and the old one is destroyed, so
// give it fresh, demand-zero pages here, just before Studio puts it back. Its
// top page holds the header that Studio links and reads. Studio asks for the
// processor to pick the list.
extern "C" int recycleStack(size_t *cpu, const uintptr_t *header, uintptr_t frame) {
    constexpr size_t size = 256 * 1024;
    mach_vm_address_t bottom = header[5];
    auto outside = [&](uintptr_t p) { return p - bottom + roomBelow(size) >= size + roomBelow(size); };
    if (header[6] == size - 128 && !header[7] && (uintptr_t)header - bottom == size - 128 &&
        !(bottom % vm_page_size) && outside((uintptr_t)cpu) && outside(frame)) {
        clearBelow(bottom, size);
        mach_vm_allocate(mach_task_self(), &bottom, size - vm_page_size, VM_FLAGS_FIXED | VM_FLAGS_OVERWRITE);
    }
    return pthread_cpu_number_np(cpu);
}

// Studio keeps up to 100 objects of each class for the next ones, 3 to 4 MiB
// after a test in a finished game. When it runs out of memory it empties these
// stores with this function. Do the same at rest.
extern "C" void emptyPools() {
    if (!lacks("emptyPools")) ((void (*)())(base + 0x497dbd4))();
}

// Some of Studio's tasks wait for an answer that another part of it gets from the web,
// such as what a pass costs. A game that closes takes that part along, and the task
// waited until exit, with its stack and all it holds. Several can wait for one answer.
// Once nobody else has it, end their waits the way Studio stops one: there is neither
// a value nor an error.
struct Wait;
static std::mutex waitsGuard;
static Wait *waits;
struct Wait {
    void **answer, *place;
    Wait *next, **link = &waits;
    Wait(void **a, void *p) : answer(a), place(p) {
        std::lock_guard<std::mutex> lock(waitsGuard);
        if ((next = waits)) next->link = &next;
        waits = this;
    }
    ~Wait() {
        std::lock_guard<std::mutex> lock(waitsGuard);
        if ((*link = next)) next->link = link;
    }
};
extern "C" uintptr_t waitAnswer(void *place, void *lock, uintptr_t until, void *done, void **answer) {
    Wait wait(answer, place);
    return ((uintptr_t (*)(void *, void *, uintptr_t, void *))(base + 0x67c0))(place, lock, until, done);
}
extern "C" void endWaits() {
    if (lacks("endWaits")) return;
    std::lock_guard<std::mutex> lock(waitsGuard);
    std::map<void *, long> waiting;
    for (auto wait = waits; wait; wait = wait->next) waiting[wait->answer[1]]++;
    for (auto wait = waits; wait; wait = wait->next) {
        auto owners = (std::atomic<long> *)wait->answer[1]; // behind its vtable, less one: strong, weak
        if (!owners || owners[1] + 1 != waiting[owners] || owners[2]) continue;
        // Until there is an answer, its two marks for a value and an error hold whatever the
        // memory held before. The task would follow an old address or copy a text of any length.
        auto answer = (std::atomic<bool> *)wait->answer[0];
        auto &there = answer[at(0xebc37c, 0x50)];
        if (!there) {
            answer[at(0xebbdd0, 0x28)] = false;
            answer[at(0xebbe08, 0x30) + sizeof(std::string)] = false;
            there = true;
        }
        ((void (*)(void *))(base + 0x2f16bbc))(wait->place);
    }
}

// Each upload keeps its place twice, for success and failure. Let both callbacks
// carry just the test's number until the reply comes. The next test can reuse the
// address, but never the number. Studio still copies and destroys the callbacks.
template<unsigned N> static const Reply *packMethods(const Reply *methods) {
    static const auto invoke = methods->invoke;
    static const Reply wrapped{[](char *request, char *result) {
        auto &model = ((Object *)request)[1];
        {
            std::lock_guard<std::mutex> hold(testsGuard);
            for (auto &place : places)
                if (place.id && place.id == (uintptr_t)model.get()) {
                    if (auto pin = place.self.lock()) model = Object(pin, place.model);
                    break;
                }
        }
        if (model.use_count()) invoke(request, result);
    }, methods->copy, methods->move, methods->destroy};
    return &wrapped;
}
extern "C" void packReply(void *out, size_t size, size_t align, void *input, const Reply *methods, void *make, unsigned kind) {
    auto &model = ((Object *)input)[1];
    uintptr_t id = 0;
    {
        std::lock_guard<std::mutex> hold(testsGuard);
        for (auto &place : places) if (place.model == model.get() && !place.self.expired()) id = place.id;
    }
    if (id) {
        static const decltype(&packMethods<0>) wrap[] = {packMethods<0>, packMethods<1>, packMethods<2>, packMethods<3>};
        methods = wrap[kind](methods);
        model = Object(Object{}, (void *)id);
    }
    ((decltype(&imageRequest))(base + 0x6dec))(out, size, align, input, methods, make);
}

// Studio finishes texture packs with requests and with tasks and timers of their place, as it
// makes only so many a second. When a test ends first, some of these never run, and
// TexturePackGenerator kept the whole place for the packs that were missing. Once only it and
// Studio's scheduler have the place, nobody is left to finish them. Take the entry out as
// Studio does after the last pack, and the scheduler lets go as well. While anybody else has
// it, an answer can still come.
extern "C" bool endPacks() {
    if (lacks("endPacks")) return false;
    std::vector<std::pair<char *, Object>> held; // until after the lock
    {
        std::lock_guard<std::mutex> hold(testsGuard);
        for (auto &place : places)
            if (auto model = place.self.lock()) held.emplace_back(place.model, model);
    }
    if (held.empty()) return false;
    auto generator = *(char **)((void *(*)())(base + 0x1ccd574))();
    if (!generator) return false;
    bool waiting = false;
    StudioLock lock(*(uintptr_t *)(generator + at(0x449ef54, 0x50)));
    for (auto &place : held) {
        auto count = place.second.use_count();
        if (count > 3) waiting = true;
        if (count == 3) ((bool (*)(void *, char **))(base + 0x44a2cb4))(generator + at(0x449ef68, 0xa8), &place.first);
    }
    return waiting;
}

// Hundreds of these stacks wait for a task, each with that one page, and a few
// larger ones with all they ever used. At rest take them out of Studio's free
// lists, one for each power of two, the way a new task does, give all their
// pages back, and hand them out again when Studio asks macOS for another stack.
struct Stack { char *guard; size_t size; }; // both with the guard page below
static std::mutex stacksGuard;
static std::vector<Stack> stacks;
extern "C" void putStacksAway() {
    if (lacks("putStacksAway")) return;
    auto scheduler = (size_t *)(base + 0xd1ee800);
    auto take = (const uintptr_t *(*)(void *, unsigned))(base + 0x2f29200);
    std::vector<Stack> found;
    for (unsigned kind = 64 * 1024; kind <= 2048 * 1024; kind *= 2)
        while (auto header = take(scheduler, kind)) {
            mach_vm_address_t bottom = header[5];
            size_t size = mach_vm_round_page(header[6] + 128);
            clearBelow(bottom, size);
            if (mach_vm_allocate(mach_task_self(), &bottom, size, VM_FLAGS_FIXED | VM_FLAGS_OVERWRITE)) continue;
            size += vm_page_size;
            found.push_back({(char *)bottom - vm_page_size, size});
            __atomic_fetch_sub(scheduler, size, __ATOMIC_RELAXED); // the bytes Studio has mapped
        }
    std::lock_guard<std::mutex> lock(stacksGuard);
    stacks.insert(stacks.end(), found.begin(), found.end());
}
extern "C" void *mapStack(void *at, size_t size, int access, int flags, int file, off_t offset) {
    {
        std::lock_guard<std::mutex> lock(stacksGuard);
        for (auto i = stacks.size(); i--;)
            if (stacks[i].size == size) {
                auto stack = stacks[i].guard;
                stacks[i] = stacks.back();
                stacks.pop_back();
                return stack;
            }
    }
    auto room = roomBelow(size - vm_page_size);
    auto guard = (char *)mmap(at, room + size, access, flags, file, offset);
    if (guard == MAP_FAILED) return guard;
    mprotect(guard + vm_page_size, room, PROT_READ | PROT_WRITE);
    return guard + room;
}

// Studio's threads run some of its tasks on stacks of their own, of 512 KiB or 2 MiB.
static int startThread(pthread_t *thread, const pthread_attr_t *given, void *(*run)(void *), void *of) {
    constexpr size_t enough = 64 << 20;
    pthread_attr_t own;
    size_t size;
    void *stack;
    if (given) own = *given;
    else pthread_attr_init(&own);
    if (!pthread_attr_getstackaddr(&own, &stack) && !stack && !pthread_attr_getstacksize(&own, &size) && size < enough)
        pthread_attr_setstacksize(&own, enough);
    return pthread_create(thread, &own, run, of);
}
__attribute__((used, section("__DATA,__interpose")))
static const struct { decltype(&pthread_create) use, orig; } threadStacks = { startThread, pthread_create };

// As on Windows, small blocks that outlive a test come from a heap of their
// own in each thread. Between blocks that go when the test ends, every few of
// them would hold a page. Nothing inside may take one of Studio's locks: a task
// that waits can go on on another thread, which would then use this heap too.
struct Lasting {
    void *before = nullptr;
    static void *use(void *heap) {
        static const auto swap = (void *(*)(void *))dlsym(RTLD_DEFAULT, "mi_heap_set_default");
        return swap(heap);
    }
    // What Studio sends goes all at once. Beside what stays it would leave holes.
    enum Kind { Kept, Unsent, History, Count };
    static void *&heap(Kind kind) {
        static __thread void *own[Count];
        return own[kind];
    }
    // A heap from mi_heap_new never takes a page back that was full once and that another
    // thread then emptied. One with a tag gives a full page away, and a thread that needs one
    // of that tag takes it once it has room. Roblox's own library can hang with tags, so only
    // with the copy from pages.py.
    static void *create(Kind kind) {
        static const auto tagged = (void *(*)(int, bool, void *))dlsym(RTLD_DEFAULT, "mi_heap_new_ex");
        static const auto plain = (void *(*)())dlsym(RTLD_DEFAULT, "mi_heap_new");
        static const bool copy = [] {
            Dl_info from;
            return dladdr((void *)plain, &from) && strstr(from.dli_fname, "/librenium-mi.dylib");
        }();
        return copy && tagged ? tagged(1 + kind, false, nullptr) : plain();
    }
    Lasting(Kind kind = Kept) {
        if (heap(kind) || (heap(kind) = create(kind))) before = use(heap(kind));
    }
    ~Lasting() { if (before) use(before); }
};

// Studio collects what scripts no longer use in small steps, and only once enough of it has
// gathered. Until then each test left what Edit's plugins had connected to, on about 15 pages.
// Have it all collected once at rest, in the job that holds the place's lock for this. That
// takes 4 to 21 ms in a finished game.
static std::atomic<bool> scriptsAsked;
extern "C" void askScripts() { scriptsAsked = true; }

// Studio loads each module in a thread of its own, which nobody needs afterwards. A client loads 18,000 modules of
// Roblox's interface as it starts. Until Studio's collector got to them each such thread kept its first stack and list
// of calls, and between those lay what stays of the modules: 20 MiB of holes. So the next module gets both. Luau makes
// new ones should anybody still use the thread.
struct Loading { const void *machine; int modules, steps; };
static std::mutex loadingLock;
[[clang::no_destroy]] static std::vector<Loading> loadings;
[[clang::no_destroy]] static std::vector<const char *> loadingThreads;
static void countLoad(const char *thread) {
    std::lock_guard<std::mutex> hold(loadingLock);
    const auto machine = *(void **)(thread + at(0x47d3428, 0x20)); // global_State
    auto at = std::find_if(loadings.begin(), loadings.end(), [&](auto &one) { return one.machine == machine; });
    if (at == loadings.end()) {
        if (loadings.size() == 8) loadings.erase(loadings.begin()); // its test ended first
        at = loadings.insert(loadings.end(), {machine, 0, 0});
    }
    ++at->modules;
    at->steps = 0;
    if (loadingThreads.size() == 256) loadingThreads.erase(loadingThreads.begin()); // one that waited, and ended elsewhere
    loadingThreads.push_back(thread);
}
extern "C" void finishModule(void *context, void *module, void *machine, void *shared, char *thread, uintptr_t status, uintptr_t more) {
    ((decltype(&finishModule))(base + 0x4801394))(context, module, machine, shared, thread, status, more);
    {
        std::lock_guard<std::mutex> hold(loadingLock);
        auto at = std::find(loadingThreads.rbegin(), loadingThreads.rend(), thread);
        if (at == loadingThreads.rend()) return;
        loadingThreads.erase(std::next(at).base());
    }
    if ((int)status || thread[at(0x3609e34, 3)] || *(char **)(thread + at(0x36090a8, 0x40)) != *(char **)(thread + at(0x3609088, 0x80))) return; // still in a call
    ((void (*)(char *, int))(base + 0x3608f2c))(thread, int(*(char **)(thread + at(0x35f97c4, 0x18)) - *(char **)(thread + at(0x3608f5c, 0x38))) / 16 + 1); // luaD_reallocstack
    ((void (*)(char *, int))(base + 0x3609060))(thread, 1); // luaD_reallocCI
}

// Studio's collector only looks at how much scripts hold themselves. A copy that a script made and destroyed can be
// large, and stays until the collector reaches its handle. So go through a place's scripts once its loading has paused
// for a step, five seconds later, and whenever the process has grown by 16 MiB, a millisecond in each step.
struct Swept { const void *machines; uint64_t due; size_t low; int rounds[3]; };
static Swept &sweptPlace(const void *machines, uint64_t now) {
    static std::mutex guard;
    static Swept places[8]; // three at most are open at once
    static unsigned next;
    std::lock_guard<std::mutex> hold(guard);
    for (auto &one : places)
        if (one.machines == machines) return one;
    return places[next++ % 8] = {machines, now + 5 * NSEC_PER_SEC, 0, {}};
}
static bool loadPaused(const void *machine) {
    std::lock_guard<std::mutex> hold(loadingLock);
    auto at = std::find_if(loadings.begin(), loadings.end(), [&](auto &one) { return one.machine == machine; });
    if (at == loadings.end() || ++at->steps < 2 || at->modules < 1000) return false;
    loadings.erase(at);
    return true;
}

// Luau keeps blocks of one size together on pages of 14 KiB, goes on with the page that had one freed last, and never
// moves any. A player's scripts load 18,000 modules, and what stays of that lies on twice the pages it needs, 25 MiB.
// So put the fullest pages first, and move what tables hold and the stacks and lists of calls of threads that wait
// from the emptiest ones there. Luau itself makes these anew when they grow, and nothing else keeps their address.
// It does so between two steps of scripts. A stack keeps the room that its calls were promised.
struct LuauPage {
    LuauPage *before, *after, *previous, *next; // of all pages, and of those with room
    int size, block;
    void *freed;
    int fresh, used; // the last block that was never used, as an offset
};
static bool knownPages() {
    static const bool known = at(0x3610c40, 0x8) == offsetof(LuauPage, after) && at(0x3610b98, 0x18) == offsetof(LuauPage, next) &&
        at(0x3610ad8, 0x24) == offsetof(LuauPage, block) && at(0x3610ad0, 0x30) == offsetof(LuauPage, fresh) &&
        at(0x3610ae8, 0x34) == offsetof(LuauPage, used);
    return known;
}
static void packScripts(char *thread) {
    if (lacks("packScripts") || !knownPages()) return;
    const auto machine = *(char **)(thread + at(0x47d3428, 0x20));
    const auto lists = {(LuauPage **)(machine + at(0x3610aac, 0x78)), (LuauPage **)(machine + at(0x361085c, 0x1f8))}; // of objects, of the rest
    // The byte map follows the array of 32-bit block sizes. The two free lists can be in either order.
    const int head = at(0x3610ae0, 0x40), kinds = at(0x3610aa4, 0xa0) / sizeof(uint32_t);
    auto count = [&](const LuauPage *page) { return (page->size - head) / page->block; };
    std::vector<LuauPage *> pages, emptied;
    std::vector<bool> near(1 << 16); // which 16 KiB these lie in, to look no further at most blocks
    for (auto list : lists)
        for (int kind = 0; kind < kinds; ++kind) {
            pages.clear();
            for (auto page = list[kind]; page; page = page->next) pages.push_back(page);
            if (pages.size() < 2) continue;
            std::stable_sort(pages.begin(), pages.end(), [](auto a, auto b) { return a->used > b->used; });
            LuauPage *last = nullptr;
            int room = 0, moved = 0;
            for (auto page : pages) {
                page->previous = last;
                (last ? last->next : list[kind]) = page;
                last = page;
                room += count(page) - page->used;
            }
            last->next = nullptr;
            if (list == *lists.begin()) continue; // objects stay where they are
            for (auto page = pages.rbegin(); page != pages.rend(); ++page) {
                const int full = count(*page), used = (*page)->used;
                room -= full - used;
                moved += used;
                if (2 * used > full || moved > room) break;
                emptied.push_back(*page);
                for (auto part = (uintptr_t)*page >> 14; part <= ((uintptr_t)*page + (*page)->size) >> 14; ++part) near[part & 0xffff] = true;
            }
        }
    if (emptied.size() < 16) return;
    std::sort(emptied.begin(), emptied.end());
    auto leaves = [&](const void *block) {
        return near[(uintptr_t)block >> 14 & 0xffff] && std::binary_search(emptied.begin(), emptied.end(), ((LuauPage **)block)[-1]);
    };
    auto moveBlock = [&](void *&block, size_t size, uint8_t category) { // luaM_realloc_
        if (size && size <= 1024 && leaves(block)) block = ((void *(*)(char *, void *, size_t, size_t, int))(base + 0x3611990))(thread, block, size, size, category);
    };
    for (auto page = *(LuauPage **)(machine + at(0x3610ab8, 0x1b8)); page; page = page->after) {
        if (page->block != 48 && page->block != 144) continue; // tables and threads, beside others of these sizes
        for (int i = page->fresh + page->block; i < count(page) * page->block; i += page->block) {
            auto object = (char *)page + head + i;
            if (*object == 6) {
                auto &array = *(void **)(object + at(0x3618454, 0x28));
                moveBlock(*(void **)(object + at(0x3618424, 0x20)), size_t(32) << object[at(0x3618438, 4)], object[2]);
                if (array && !(object[at(0x361845c, 6)] & 2)) moveBlock(array, *(int *)(object + at(0x3618464, 8)) * 16ul, object[2]); // no array in one piece with more
            } else if (*object == 9 && (uint8_t)object[at(0x3609e34, 3)] <= 1) { // over or not begun, or waiting
                const auto stack = *(char **)(object + at(0x3608f5c, 0x38)), first = *(char **)(object + at(0x3609088, 0x80));
                const auto call = *(char **)(object + at(0x36090a8, 0x40));
                auto top = *(char **)(object + at(0x35f97c4, 0x18));
                for (auto one = first; one <= call; one += 0x30) top = std::max(top, *(char **)(one + at(0x35fb008, 0x10)));
                if (*(int *)(object + at(0x3613938, 0x48)) <= 64 && leaves(stack)) ((void (*)(char *, int))(base + 0x3608f2c))(object, int(top - stack) / 16); // luaD_reallocstack
                if (*(int *)(object + at(0x3613914, 0x4c)) <= 21 && leaves(first)) ((void (*)(char *, int))(base + 0x3609060))(object, int(call - first) / 0x30 + 1); // luaD_reallocCI
            }
        }
    }
}

// A place has three machines, in a row before this list of those to step.
static char *scriptThread(char *machines, int machine) {
    auto field = machines - at(0x47d31ec, 0x960) + machine * at(0x47d3290, 0x320) + at(0x47d3400, 0x118);
    return (char *)(*(uintptr_t *)field ^ (uint32_t)(uintptr_t)field * 0x100000001ul); // Studio keeps it mixed with where it lies
}
extern "C" void returnPages();
static void sweepScripts(char *machines) {
    const auto began = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
    auto &place = sweptPlace(machines, began);
    if (began >= place.due) {
        place.due = began + NSEC_PER_SEC / 2;
        task_vm_info_data_t info;
        mach_msg_type_number_t count = TASK_VM_INFO_COUNT;
        size_t bytes = task_info(mach_task_self(), TASK_VM_INFO, (task_info_t)&info, &count) ? 0 : info.phys_footprint;
        if (bytes >= place.low + (16 << 20)) {
            place.low = bytes;
            for (auto &rounds : place.rounds) rounds = 2; // what died behind the first is left for the second
        } else place.low = std::min(place.low, bytes);
    }
    bool swept = false;
    for (int i = 0; i < 3; ++i) {
        const auto thread = scriptThread(machines, i);
        auto &rounds = place.rounds[i];
        if (loadPaused(*(void **)(thread + at(0x47d3428, 0x20)))) rounds = 2;
        while (rounds && clock_gettime_nsec_np(CLOCK_UPTIME_RAW) - began < NSEC_PER_MSEC)
            if (((int (*)(void *, int, int))(base + 0x35fcda8))(thread, 6, 64) && !--rounds) { // lua_gc, LUA_GCSTEP in KiB
                packScripts(thread);
                swept = true;
            }
    }
    if (swept && !place.rounds[0] && !place.rounds[1] && !place.rounds[2]) returnPages();
}
// Remember threads waiting when the player joins. Refresh at Stop unless
// somebody already left and one of those threads could be saving for them.
enum class Last { Before, Join, Joined, Ready, Check, Done };
static std::atomic<Last> lastScripts;
static void checkWaiting(char *machines) {
    auto phase = lastScripts.load();
    if (phase != Last::Join && phase != Last::Check && !(stopAsked && (phase == Last::Before || phase == Last::Joined))) return;
    if (lacks("checkWaiting") || lacks("packScripts") || !knownPages()) return;
    auto context = ((char *(*)(char *))(base + 0x47bc488))(scriptThread(machines, 0));
    if (!context) return;
    auto model = ((void *(*)(void *))(base + 0x49792d8))(context);
    if (!model || ((int (*)(void *))(base + 0x497e820))(model) != 2) return;
    static std::set<char *> before;
    if (phase != Last::Check) before.clear();
    int more = 0, head = at(0x3610ae0, 0x40);
    for (int i = 0; i < 3; ++i) {
        auto machine = *(char **)(scriptThread(machines, i) + at(0x47d3428, 0x20));
        for (auto page = *(LuauPage **)(machine + at(0x3610ab8, 0x1b8)); page; page = page->after) {
            if (page->block != 144) continue;
            for (int j = page->fresh + page->block; j + page->block <= page->size - head; j += page->block) {
                auto p = (char *)page + head + j;
                if (*p != 9 || p[at(0x3609e34, 3)] != 1) continue;
                if (phase != Last::Check) before.insert(p);
                else if (!before.count(p)) ++more;
            }
        }
    }
    if (more == 1) before.clear();
    lastScripts = phase == Last::Join ? Last::Joined : more == 1 ? Last::Done : Last::Ready;
}
extern "C" void stepScripts(char *machines) {
    checkWaiting(machines);
    // Of every Luau machine, and with those of actors.
    if (scriptsAsked.exchange(false)) {
        ((void (*)(void *, uintptr_t, bool))(base + 0x47d31b0))(machines, 0, true);
        for (int i = 0; i < 3; ++i) packScripts(scriptThread(machines, i));
    } else sweepScripts(machines);
    ((void (*)(void *))(base + 0x47d38ec))(machines);
}

// Studio asks for the version of macOS in every event of its telemetry and for each game.
// Its workers have no autorelease pool, so the text Foundation made each time stayed until exit.
extern "C" const char *versionText(NSString *version) {
    @autoreleasepool {
        static const auto text = strdup(version.UTF8String);
        return text;
    }
}

// For each player the server keeps how much was sent of each class, and the player's client does so too: eight lists of
// 208 KiB, with the same numbers in every record to begin with. Only what is sent changes one, and most classes
// never are. So the pages of all these lists are the first one's until something is written there.
static void shareSums(const char *begin, const char *end) {
    constexpr size_t record = 288;
    static std::mutex guard;
    static std::string first;
    static mach_vm_address_t kept;
    static size_t phase, size;
    mach_vm_address_t from = round_page((uintptr_t)begin), to = trunc_page((uintptr_t)end);
    if (to <= from || memcmp(begin, begin + record, end - begin - record)) return;
    vm_prot_t now, most;
    auto task = mach_task_self();
    std::lock_guard<std::mutex> hold(guard);
    if (!kept) {
        first.assign(begin, record);
        phase = from - (uintptr_t)begin;
        size = to - from;
        if (mach_vm_remap(task, &kept, size, 0, VM_FLAGS_ANYWHERE, task, from, true, &now, &most, VM_INHERIT_NONE)) kept = 0;
    } else if (phase == from - (uintptr_t)begin && size == to - from && !memcmp(begin, first.data(), record))
        mach_vm_remap(task, &from, size, 0, VM_FLAGS_FIXED | VM_FLAGS_OVERWRITE, task, kept, true, &now, &most, VM_INHERIT_NONE);
}
extern "C" void makeSums(char *sums, void *classes) {
    ((decltype(&makeSums))(base + 0x6930a50))(sums, classes);
    for (int i = 0; i < 8; ++i) {
        auto list = (char **)(sums + i * at(0x6930a88, 0x88) + at(0x692eb18, 0x20));
        shareSums(list[0], list[1]);
    }
}

// Every new part gets a body of 760 bytes, which goes as soon as it is anchored. A place
// is loaded parts first and what is set in them afterwards, so each body left a hole the
// size of a part behind it: 60 MiB with 60,000 anchored parts. On pages of their own the
// bodies leave nothing. What each game leaves for good comes here too: its EngineContext,
// 216 bytes, and what the physics keep to move a part smoothly, 272 bytes for each. So do
// the three blocks that describe a property once an InstanceProxy has used it.
extern "C" void *makeBody(size_t size) {
    Lasting blocks;
    return ((void *(*)(size_t))(base + 0x42d7680))(size);
}

// libdispatch keeps up to 1,024 used blocks of 64 bytes for each thread, wherever they lay.
// Several come with every message Studio sends to its main thread, and with every question
// to macOS whether the camera and the microphone are allowed.
extern "C" id lasting(id (^work)()) {
    Lasting blocks;
    return work();
}
extern "C" void sendLasting(dispatch_queue_t to, dispatch_block_t message) {
    Lasting blocks;
    dispatch_async(to, message);
}

static void *copyLasting(uintptr_t place, void *to, const void *from, Lasting::Kind kind = Lasting::Kept) {
    Lasting blocks(kind);
    return ((void *(*)(void *, const void *))place)(to, from);
}
// The latest 1,000 session changes, about five for each test, with all their texts.
extern "C" void *noteSession(void *to, const void *from) { return copyLasting(base + 0x4619bc4, to, from, Lasting::History); }
// LogService's latest 512 messages.
extern "C" void *keepMessage(void *to, const void *from) { return copyLasting(base + 0x512cb18, to, from); }
// What each test leaves for good, tens of bytes: the address of its server and a record
// that the renderer has.
extern "C" void *noteAddress(void *to, const void *from) { return copyLasting(base + 0x391d654, to, from); }
extern "C" void *noteDrawing(void *to, const void *from) { return copyLasting(base + 0x4465dc4, to, from); }
// The latest 300 steps of what Studio times, such as opening a place.
extern "C" void *listStep(void *to, const void *from) { return copyLasting(base + 0x44d14d8, to, from); }
__attribute__((used)) static Object noteStep(const void *) __asm__("_noteStep");
static Object noteStep(const void *step) {
    Lasting blocks;
    return ((Object (*)(const void *))(base + 0x44cd04c))(step);
}
// The first input object and its control block can outlive dozens of tests.
// Only move those created by Qt's main thread. A Studio task can change threads.
__attribute__((used)) static Object firstInput(const void *, const void *, const void *, const void *) __asm__("_firstInput");
static Object firstInput(const void *tag, const void *type, const void *state, const void *model) {
    auto make = (decltype(&firstInput))(base + 0x75c77c0);
    if (!pthread_main_np()) return make(tag, type, state, model);
    Lasting blocks(Lasting::History);
    return make(tag, type, state, model);
}
// What is told with each of the counts that telemetry has not sent yet, some 200 of them
// after a test: maps with a block for every number and name.
extern "C" void *copyFields(void *to, const void *from) { return copyLasting(base + 0x3665fd0, to, from, Lasting::Unsent); }
extern "C" void *copyCounts(void *to, const void *from) { return copyLasting(base + 0x365b834, to, from, Lasting::Unsent); }
// Put the records and their names beside those maps. Studio frees them together.
extern "C" void *newCount(size_t size) {
    Lasting blocks(Lasting::Unsent);
    return ((decltype(&newCount))(base + 0x42d7680))(size);
}
extern "C" void copyCountName(void *to, const char *from, size_t size) {
    Lasting blocks(Lasting::Unsent);
    ((decltype(&copyCountName))(base + 0x51b8))(to, from, size);
}

// Separate the network library's allocations from the game objects freed at Stop.
extern "C" void *networkMemory(size_t size) {
    Lasting blocks;
    return ((void *(*)(size_t))(base + 0x42d7a6c))(size);
}

// What FreeType keeps of each font, and of the glyphs that a test asked for first.
extern "C" void *fontMemory(size_t size) {
    Lasting blocks;
    return ((void *(*)(size_t))(base + 0x42d7c04))(size);
}

// LogService keeps the latest 512 web requests of every script and of Studio, each as a
// table with a dozen blocks, 0.5 MiB in all. Between what a test lets go of they held
// 7 MiB of pages. Keep a copy, made the way Studio makes its own.
extern "C" void keepResult(void *results, const Object &result) {
    Object copy;
    {
        Lasting blocks;
        copy = ((Object (*)())(base + 0x3ce20))();
        // next, hash, name, type, value
        for (auto from = *(char **)((char *)result.get() + library(0x10)); from; from = *(char **)from) {
            auto name = from + library(0x10);
            char none;
            auto to = ((char *(*)(void *, void *, void *, void *, void *))(base + 0xf8e30))(copy.get(), name, &none, &name, &none);
            *(void **)(to + library(0x28)) = *(void **)(from + library(0x28));
            ((void (*)(void *, void *))(base + 0x1e520))(to + library(0x30), from + library(0x30));
        }
    }
    ((decltype(&keepResult))(base + 0x512d710))(results, copy);
}

// What Studio's Output shows. LogService hears it, once for each of its data models, and tells
// plugins less: any line with a table is plain information there, an instance is every property
// it has, a text in a table has no quotes, and nothing comes any more once a plugin is unloaded.
// So write each line down for the driver as LogService hears it.
struct Writing { // how LogService has its values written
    bool all[2] = {true, true};
    alignas(8) void *filter[4] = {};
    bool more[6] = {true, false, false, false, true, false};
    unsigned most = 2048;
};
struct Written {
    std::string text;
    int part;
};
static std::string outputValue(char *value, const Writing &how, bool inside) {
    enum { Text = 6, Instance = 8, List = 0x24, Map, Values, Printed = 0x45, Dictionary = 0x4b };
    static const bool known = at(0x12c8ac, 0x52) == 0x52; // the last kind there is
    auto kind = *(int *)(*(char **)value + at(0x12c8a8, 0x30));
    if (known && kind == Printed) return outputValue(*(char **)(value + at(0xdb8a4, 0x30)), how, inside);
    if (!known || (kind != List && kind != Map && kind != Values && kind != Dictionary)) {
        auto write = (Written (*)(void *, const Writing *, int))(base + 0x12c870);
        auto text = write(value, &how, kind == Instance ? 0 : 100).text;
        return kind == Text && inside ? '"' + text + '"' : text;
    }
    struct Rows { char *first, *last, *end; };
    auto rows = ((Rows (*)(void *, const Writing *))(base + 0x12dfd0))(value, &how);
    std::string text = "{";
    for (auto row = rows.first; row != rows.last;) {
        text += *(std::string *)row + " = " + outputValue(row + sizeof(std::string), how, true);
        if ((row += at(0x137d30, 0x70)) != rows.last) text += ", ";
        if (text.size() < how.most) continue;
        text += "... ";
        break;
    }
    auto drop = &rows;
    ((void (*)(Rows **))(base + 0x137d00))(&drop);
    return text + "}";
}

// Each step of a test runs all that listens to it, and a Stop waits for the step. What never yields has
// Studio's 10 s every time. Once a test is to stop, a client's script has one second of work and half as
// much each further time. A server may have something to save, for which its first one has the 10 s.
// As in the Windows build (due_threads.rs).
struct RunningScripts {
    struct Turn { double began; pthread_t thread; uint64_t seen, worked; };
    std::weak_ptr<void> context;
    bool stops = false; // its test is to stop. The next one can start while it closes.
    bool edit = false;
    double stopped = 0; // Studio's time as the first of its scripts was looked at after that
    std::vector<Turn> turns;
    std::vector<std::pair<uintptr_t, int>> ended; // what ran out of time, and how often
    // The seconds that the script which went on at `began` has worked since the first look.
    double work(double began) {
        auto now = clock_gettime_nsec_np(CLOCK_THREAD_CPUTIME_ID);
        auto turn = std::find_if(turns.begin(), turns.end(), [&](auto &t) { return t.began == began; });
        if (turn == turns.end()) {
            if (turns.size() == 16) turns.erase(turns.begin());
            turn = turns.insert(turns.end(), Turn{began, pthread_self(), now, 0});
        }
        if (turn->thread == pthread_self()) turn->worked += now - turn->seen;
        turn->thread = pthread_self();
        turn->seen = now;
        return turn->worked / 1e9;
    }
};
constexpr double shortest = 0.02, longest = 10;
static std::mutex scriptsGuard;
static std::vector<RunningScripts> everyScripts;
static RunningScripts &scriptsOf(char *context) {
    auto &self = *(std::weak_ptr<void> *)(context + 8);
    for (auto &s : everyScripts)
        if (!s.context.owner_before(self) && !self.owner_before(s.context)) return s;
    auto gone = [](auto &s) { return s.context.expired(); };
    everyScripts.erase(std::remove_if(everyScripts.begin(), everyScripts.end(), gone), everyScripts.end());
    everyScripts.emplace_back();
    everyScripts.back().context = self;
    return everyScripts.back();
}
// Scripts that had less time than Studio gives, and until when their errors can come. One that catches its
// error may print nothing.
static std::atomic<int> cuts;
static std::atomic<uint64_t> cutsEnd;
static void testBegins() {
    stopAsked = false;
    lastScripts = Last::Before;
    cuts = 0;
}
extern "C" void testStops() {
    stopAsked = true;
    {
        std::lock_guard<std::mutex> hold(scriptsGuard);
        for (auto &s : everyScripts) s.stops = !s.edit;
    }
    scriptsGoOn();
}
// While a Solo starts, Studio's Stop only gives up that start. When all its steps are done, Studio notes a moment
// later, in a task of Qt's thread, that the test runs, and forgets there what was asked for meanwhile. A Stop
// between the two came to nothing, and EndTest works once. So ask for it again once the test runs.
static struct { char *manager, *state; } lastStop; // main thread
extern "C" void stopTest(char *manager) {
    testStops();
    auto steps = *(void ***)(manager + at(0x294a48c, 0x310));
    lastStop = {manager, ((char *(*)(void *))((uintptr_t *)*steps)[at(0x294a494, 0x48) / 8])(steps)};
    ((decltype(&stopTest))(base + 0x294a478))(manager);
}
static void soloStarted(char *const *task) {
    auto state = task[1];
    bool stops = state[at(0x294a49c, 0x1c)] && *(int *)(state + at(0x294a4a8, 0x18)) == 1;
    ((decltype(&soloStarted))(base + 0x29079a0))(task);
    if (stops && lastStop.state == state) ((decltype(&stopTest))(base + 0x294a478))(lastStop.manager);
}
// Without its driver Studio only saves the last edits. No script may hold that up for more than the 10 s,
// whatever ScriptContext:SetTimeout says.
extern "C" bool driverGone();
static bool testEnds(char *context) {
    std::lock_guard<std::mutex> hold(scriptsGuard);
    auto &scripts = scriptsOf(context);
    return scripts.stops |= stopAsked && !scripts.edit;
}

// A script of a test stands still, at a breakpoint or at an error that the test is to stop at. Nobody sees that here,
// and nobody can press Resume. So the driver tells where it is, and once a test is to stop, its scripts go on by
// themselves: the server's last ones save the game. As in the Windows build (stands.rs).
struct Stands {
    std::weak_ptr<void> debugger; // the place's ScriptDebuggerService
    std::string script, error;
    int line;
};
static std::mutex standsGuard;
static std::vector<Stands> everyStands;
static thread_local char *stopped; // the Luau thread that the debugger stops
static void nameStands() {
    auto at = std::find_if(everyStands.begin(), everyStands.end(), [](auto &s) { return !s.debugger.expired(); });
    @autoreleasepool {
        if (at == everyStands.end()) return tellStands(nil);
        auto text = [](const std::string &of) {
            return [NSString stringWithUTF8String:of.c_str()] ?: @"(not a text)"; // but any bytes
        };
        auto told = [NSMutableDictionary dictionaryWithObjectsAndKeys:text(at->script), @"script", @(at->line), @"line", nil];
        if (!at->error.empty()) told[@"error"] = text(at->error);
        tellStands(told);
    }
}
// What Studio does where the game's own OnStopped fails. The place takes nothing else while a script stands.
static void goOn(void *debugger) {
    static void *const does[] = {(void *)(base + 0x484000c)};
    struct { void *debugger[3]; uintptr_t does; } call = {{debugger}, (uintptr_t)does | 2};
    if (auto model = ((void *(*)(void *))(base + 0x49792d8))(debugger))
        ((void (*)(void *, void *, int))(base + 0x4976710))(model, &call, 1);
}
extern "C" void scriptsGoOn() {
    std::vector<Object> stand;
    {
        std::lock_guard<std::mutex> hold(standsGuard);
        for (auto &s : everyStands)
            if (auto debugger = s.debugger.lock()) stand.push_back(std::move(debugger));
    }
    for (auto &debugger : stand) goOn(debugger.get());
}
// A BindToClose that begins while another script stands never goes on.
static bool runsOn(char *l) { return testEnds(((char *(*)(char *))(base + 0x47bc488))(l)); }
namespace {
bool endsUnasked(char *l) {
    return runsOn(l) && !inEditor(((void *(*)(char *))(base + 0x49792d8))(((char *(*)(char *))(base + 0x47bc488))(l)));
}
}
extern "C" bool pauseAt(void *server, char *l, void *at, int why, int more) {
    if (runsOn(l)) return false;
    stopped = l;
    return ((decltype(&pauseAt))(base + 0x48318f0))(server, l, at, why, more);
}
extern "C" bool pauseOn(void *server, char *l, int why) {
    if (runsOn(l)) return false;
    stopped = l;
    return ((decltype(&pauseOn))(base + 0x483636c))(server, l, why);
}
// A place that closes takes its debugger's connection away while another thread may still be about to send
// something on it. One that Studio couldn't read closes as soon as it is open, and that ended Studio. Nobody
// hears it any more by then. As debugger_told in spare.rs.
extern "C" void debuggerTold(void *connection, void *what, uintptr_t to) {
    if (connection) ((decltype(&debuggerTold))(base + 0x44bc0b4))(connection, what, to);
}
// ScriptDebuggerService hears that a script stopped, and has noted why. OnStopped can let it go on after this.
extern "C" void standsStill(std::string *to, const std::string &error) {
    *to = error;
    auto debugger = (char *)to - at(0x483f03c, 0x108);
    Stands now{*(std::weak_ptr<void> *)(debugger + 8), "", error, 0};
    if (error.empty() && *(std::string *)(debugger + at(0x483f030, 0xf0)) == "exception") now.error = "(not a string)";
    // Studio's lua_Debug. The first line there is is the script's, or the one that called Studio's function.
    struct { const char *script, *names[3]; int data, line; char rest[0x118]; } info = {};
    auto ask = (int (*)(char *, int, const char *, void *))(base + 0x3607ac0);
    auto l = std::exchange(stopped, nullptr);
    for (int level = 0; l && ask(l, level, "sl", &info); level++) {
        if (info.line <= 0) continue;
        now.script = info.script, now.line = info.line;
        break;
    }
    {
        std::lock_guard<std::mutex> hold(standsGuard);
        auto same = [&](auto &s) { return s.debugger.expired() || s.debugger.lock().get() == debugger; };
        everyStands.erase(std::remove_if(everyStands.begin(), everyStands.end(), same), everyStands.end());
        everyStands.push_back(std::move(now));
        nameStands();
    }
    if (stopAsked) goOn(debugger);
}
extern "C" void standsNoMore(void *to, void *first, void *last, size_t count, char *heard) {
    auto debugger = *(char **)(heard + at(0x483f108, 0x28));
    {
        std::lock_guard<std::mutex> hold(standsGuard);
        auto same = std::find_if(everyStands.begin(), everyStands.end(), [&](auto &s) { return s.debugger.lock().get() == debugger; });
        if (same != everyStands.end()) {
            everyStands.erase(same);
            nameStands();
        }
    }
    ((void (*)(void *, void *, void *, size_t))(base + 0x3bc90e4))(to, first, last, count);
}

// Studio asks this every 100 ms to see whether a script runs for too long.
extern "C" double scriptBegan(char *context) {
    if (testEnds(context) || driverGone()) ((void (*)(char *))(base + 0x482d600))(((char *(*)(char *))(base + 0x47b8340))(context)); // calls endScript
    return ((decltype(&scriptBegan))(base + 0x47bf4a4))(context);
}
enum class Time { Studios, Left, Watched, Over };
static Time timeOf(char *context, char *l) {
    enum { Client = 1, Server };
    auto kind = ((int (*)(void *))(base + 0x497e820))(((void *(*)(char *))(base + 0x49792d8))(context));
    auto began = *(double *)(((char *(*)(char *))(base + 0x47bcc04))(l) + at(0x482d7bc, 0x8));
    // What saves a game can be in the same script of a server as what never yields. Tell its functions apart.
    auto who = kind == Client ? *(uintptr_t *)(((char *(*)(char *))(base + 0x5284c))(l) + at(0x298c9d8, 0x90)) : 0;
    if (!who) who = *(uintptr_t *)(*(char **)(l + at(0x3608f5c, 0x38)) + 16); // a command has no script
    auto now = ((double (*)())(base + 0x42e8e5c))();
    std::lock_guard<std::mutex> hold(scriptsGuard);
    auto &scripts = scriptsOf(context);
    if (driverGone()) return scripts.work(began) < longest ? Time::Left : Time::Over;
    if (!scripts.stops) return Time::Studios;
    if (kind != Client && kind != Server) {
        scripts.edit = true;
        scripts.stops = false;
        return Time::Left;
    }
    if (!scripts.stopped) scripts.stopped = now;
    auto worked = scripts.work(began);
    // What had its time before the Stop, like a plugin that Studio asks about, gets no more.
    if (scripts.stopped - began >= longest) worked = longest;
    auto &ended = scripts.ended;
    auto same = std::find_if(ended.begin(), ended.end(), [&](auto &e) { return e.first == who; });
    int times = same == ended.end() ? 0 : same->second;
    if (worked < std::max(shortest, ldexp(kind == Server && ended.empty() ? longest : 1, -times)))
        return times ? Time::Watched : Time::Left;
    if (times) same->second++;
    else ended.emplace_back(who, 1);
    if (worked < longest) {
        auto now = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
        if (now > cutsEnd.exchange(now + 5 * NSEC_PER_SEC)) cuts = 0;
        cuts++;
    }
    return Time::Over;
}
// Luau calls this between any two instructions of a script until it is taken away again.
extern "C" void endScript(char *limits, char *l) {
    auto own = (decltype(&endScript))(base + 0x482d738);
    // A place that closes gives all its scripts 30 s.
    auto &closes = *(std::atomic<bool> *)(limits + at(0x482d630, 0x40));
    bool late = closes && ((double (*)())(base + 0x42e8e5c))() >= *(double *)(limits + at(0x482d644, 0x38));
    auto time = late ? Time::Studios : timeOf(((char *(*)(char *))(base + 0x47bc488))(l), l);
    if (time == Time::Studios) return own(limits, l);
    if (time == Time::Watched) return;
    if (time == Time::Over) {
        struct Allowed {
            double &seconds, had;
            ~Allowed() { seconds = had; }
        } allowed = {*(double *)(limits + at(0x482d66c, 0x28)), 0};
        allowed.had = std::exchange(allowed.seconds, shortest);
        own(limits, l); // ends the script by an exception
    }
    auto &look = *(std::atomic<uintptr_t> *)(((char *(*)(char *))(base + 0x35fe668))(l) + at(0x482387c, 0x20));
    auto mine = base + 0x482d534;
    look.compare_exchange_strong(mine, 0);
}
// Others that a Stop ends while they wait are not blamed either.
static bool isCut(const std::string &text) {
    static const std::string over = "Script timeout: exhausted allowed execution time";
    static std::mutex guard;
    static enum { None, Told, Stack } part;
    std::lock_guard<std::mutex> hold(guard);
    if (part == Stack || (part == Told && text == "Stack Begin")) {
        part = text == "Stack End" ? None : Stack;
        return true;
    }
    part = None;
    if (cuts <= 0 || clock_gettime_nsec_np(CLOCK_UPTIME_RAW) > cutsEnd || text.size() < over.size() ||
        text.compare(text.size() - over.size(), over.size(), over)) return false;
    cuts--;
    part = Told;
    return true;
}
static void writeLine(unsigned kind, unsigned whose, int side, const std::string &text) {
    struct { uint64_t at; unsigned size; uint8_t kind, whose, side, none; } head = {
        clock_gettime_nsec_np(CLOCK_UPTIME_RAW), (unsigned)text.size(), (uint8_t)kind, (uint8_t)whose, (uint8_t)side, 0};
    auto line = std::string((char *)&head, sizeof head) + text;
    static std::mutex guard;
    static int file = -1;
    static size_t size;
    std::lock_guard<std::mutex> lock(guard);
    if (file < 0 || size > 4 << 20) {
        // The driver unlinks the file once it has it open. Until then keep
        // writing here, even if a single burst spans several files.
        auto path = std::string(getenv("HOME")) + "/lines";
        int next = open(path.c_str(), O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC, 0600);
        if (next >= 0) {
            if (file >= 0) close(file);
            file = next;
        }
        size = 0;
    }
    if (file < 0) return;
    write(file, line.data(), line.size());
    size += line.size();
}
static void printError(const std::string &text) {
    enum { Error = 3, Engine = 4 };
    writeLine(Error, Engine, 0, text);
}

// Requests that wait for the line, and the files on their way, see hold.h. Their thread still asks
// while Studio's process ends, so nothing takes this away.
struct Web { std::mutex guard; hold::Line line; std::map<void *, hold::Answer> answers; };
static Web &web = *new Web;
static std::atomic<pthread_t> webThread;
// Lets go of it before Studio's own functions, in which a task can go on on another thread.
template<class F> static auto withLine(F what) {
    std::lock_guard<std::mutex> hold(web.guard);
    return what(web.line);
}
static hold::Time upTime() { return clock_gettime_nsec_np(CLOCK_UPTIME_RAW) / NSEC_PER_MSEC; }
static hold::Time filesWait() {
    auto since = withLine([](auto &line) { return line.waits(); });
    return since ? upTime() - since : 0;
}
static uint64_t filesApart(uint64_t coming) { return withLine([=](auto &line) { return line.apart(coming, upTime()); }); }
static bool filesLost() { return withLine([](auto &line) { return line.lost; }); }
// How long the thread that takes what has finished may wait for something new.
extern "C" int restForWeb(int ms) {
    if (!ms || webThread != pthread_self()) return ms;
    auto rest = withLine([&](auto &line) { return line.rest(upTime(), ms < 0 ? hold::NEVER : ms); });
    return rest == hold::NEVER ? ms : (int)rest;
}
// For how many seconds a server may keep silent, by all that curl has asked of it: 10 for questions and 30
// for a place on its way. 0 if something must not go out twice, -1 if curl asks nothing.
extern "C" int silenceFor(const char *server, uint64_t *uploaded) {
    if (webThread != pthread_self()) return -1;
    auto info = (decltype(&curl_easy_getinfo))(base + 0x350ded8);
    static const int seconds[] = {10, 30, 0};
    int most = -1;
    withLine([&](auto &line) {
        line.files.each([&](void *curl) {
            const char *url = "", *method = "";
            info(curl, CURLINFO_EFFECTIVE_URL, &url);
            info(curl, CURLINFO_EFFECTIVE_METHOD, &method);
            if (strcasecmp(hold::hostOf(url).c_str(), server)) return;
            most = std::max(most, (int)hold::does(method, url));
            if (hold::uploadUrl(url)) {
                curl_off_t bytes = 0;
                info(curl, CURLINFO_SIZE_UPLOAD_T, &bytes);
                *uploaded += bytes;
            }
        });
    });
    return most < 0 ? -1 : seconds[most];
}
// Studio's own functions for what comes of a request: a line of the header, or a part of the body.
static size_t studioTakes(bool body, const char *data, size_t n, char *request) {
    using Take = size_t (*)(const char *, size_t, size_t, char *);
    auto header = (Take)(base + 0x33f45e0), rest = (Take)(base + 0x33f45f4);
    return (body ? rest : header)(data, 1, n, request);
}
template<bool body> static size_t takeAnswer(const char *data, size_t size, size_t count, char *request) {
    auto curl = *(void **)(request + at(0x33f3e78, 0x460));
    bool stays = withLine([&](auto &) { return web.answers[curl].take(body, data, size * count); });
    return stays ? size * count : studioTakes(body, data, size * count, request);
}
static void keepAnswers(char *request, const std::string &url) {
    auto set = (decltype(&curl_easy_setopt))(base + 0x3527b60);
    auto curl = *(CURL **)(request + at(0x33f3e78, 0x460));
    if (!curl || !hold::isOurs(hold::hostOf(url.c_str())) || hold::isSignIn(url.c_str()) || lacks("finishedRequest")) return;
    set(curl, CURLOPT_HEADERFUNCTION, takeAnswer<false>);
    set(curl, CURLOPT_WRITEFUNCTION, takeAnswer<true>);
}
// Scripts whose source lies on Roblox (LinkedSource), as in old gear. Each test asks for these anew, and
// Studio's main thread stands still until all have come or failed. No test waits for that without a line:
// a script that gets none takes the source it had last. See linked.rs.
static std::atomic<int> standing; // the tests that wait for some
extern "C" void awaitLinked(void *place, void *from) {
    // The place itself opens only with all of them.
    int test = testProgram() || editModel;
    standing += test;
    ((decltype(&awaitLinked))(base + 0x47467dc))(place, from);
    standing -= test;
}
// One request asks where many files are, with the kind of each, in a packed text.
static bool asksForScripts(const std::string &body) {
    std::string text(1 << 20, 0);
    z_stream packed{};
    packed.next_in = (Bytef *)body.data();
    packed.avail_in = (uInt)body.size();
    packed.next_out = (Bytef *)text.data();
    packed.avail_out = (uInt)text.size();
    if (inflateInit2(&packed, 16 + MAX_WBITS)) return false;
    inflate(&packed, Z_FINISH);
    text.resize(packed.total_out);
    inflateEnd(&packed);
    return (text.empty() ? body : text).find("\"assetType\":\"Lua\"") != text.npos;
}
static void noteLinked(char *request, const std::string &url) {
    if (lacks("awaitLinked")) return;
    bool test = standing && request[at(0x33f37d4, 0x1ca)] && !strcmp(hold::hostOf(url.c_str()).c_str(), "assetdelivery.roblox.com") &&
                asksForScripts(*(const std::string *)(request + at(0x33f37e4, 0x140)));
    withLine([&](auto &line) { line.standsStill(*(void **)(request + at(0x33f3e78, 0x460)), test); });
}
// What came last from there in this session, for all programs of a test.
static std::string lastSource(const char *link) {
    char name[32];
    snprintf(name, sizeof name, "/linked-%zx", std::hash<std::string>()(*(const std::string *)(link + at(0x4748848, 0x8))));
    return std::string(getenv("RENIUM_EDIT_HOME")) + name;
}
// Whether Studio may load a source from there. If not, the script gets none at once.
extern "C" bool mayLoad(void *files, const char *link, void *text) {
    if (withLine([](auto &line) { return line.down(); }) && !access(lastSource(link).c_str(), R_OK)) return false;
    return ((decltype(&mayLoad))(base + 0x753e0))(files, link, text);
}
struct Loaded { int what; std::string why; };
extern "C" void giveSource(std::weak_ptr<char> &script, const Loaded &loaded, const std::shared_ptr<std::string> &source, void *others) {
    enum { Came = 1 };
    auto give = (decltype(&giveSource))(base + 0x4747804);
    auto lives = script.lock();
    if (!lives) return give(script, loaded, source, others);
    auto file = lastSource((*(const char *(**)(void *))(*(char **)lives.get() + at(0x4748820, 0x268)))(lives.get()));
    std::ifstream had(file);
    std::string last{std::istreambuf_iterator<char>(had), {}};
    if (loaded.what != Came) {
        if (!had.is_open()) return give(script, loaded, source, others);
        return give(script, {Came, {}}, std::make_shared<std::string>(std::move(last)), others);
    }
    give(script, loaded, source, others);
    if (!source || (had.is_open() && last == *source)) return;
    // Another program of the test may be reading it.
    auto part = file + "-" + std::to_string(getpid()) + "-" + std::to_string((uintptr_t)pthread_self());
    if (std::ofstream(part) << *source << std::flush) rename(part.c_str(), file.c_str());
    else unlink(part.c_str());
}

// A test's player reads which kind of creator the game has, and which chat, from what it joins with. Where
// one is missing Studio takes whatever lies on its stack, and Roblox's own scripts, such as the player list,
// fail with a kind that doesn't exist.
extern "C" bool readKind(void *kinds, const char *name, int *kind) {
    *kind = 0; // User, Classic
    return ((decltype(&readKind))(base + 0x2f5f844))(kinds, name, kind);
}

// Studio has only so many requests out at once: twice FIntHttpCurlMaxCachedHandlesPerHost, or four times
// while one can't wait. Those that wait for the line take none of these places, or the plugin of ours,
// which asks the driver the same way, would wait as well.
static int withHeld(int places) {
    return places + (int)withLine([](auto &line) { return line.waiting(); });
}
extern "C" int requestPlaces() { return withHeld(((int (*)())(base + 0x33e68ac))()); }
extern "C" int urgentPlaces() { return withHeld(((int (*)())(base + 0x33e68bc))()); }

// A request on its way to curl's others, before any of it can go out. See net.rs.
extern "C" CURLMcode addRequest(CURLM *multi, CURL *curl) {
    auto set = (decltype(&curl_easy_setopt))(base + 0x3527b60);
    const char *url = "";
    ((decltype(&curl_easy_getinfo))(base + 0x350ded8))(curl, CURLINFO_EFFECTIVE_URL, &url);
    // Studio's curl was built without the part that signs in to a proxy, and leaves out the name and
    // password in https_proxy. So they are a line of their own, which only the proxy gets.
    static const auto login = [] {
        auto login = getenv("RENIUM_PROXY_LOGIN");
        auto line = std::string("Proxy-Authorization: Basic ") + (login ?: "");
        return login ? new curl_slist{strdup(line.c_str()), nullptr} : nullptr;
    }();
    if (login) set(curl, CURLOPT_PROXYHEADER, login);
    static const char *renewals = getenv("RENIUM_RENEWALS");
    if (renewals && !strncmp(url, renewals, strlen(renewals))) set(curl, CURLOPT_NOPROXY, "*");
    // As on Windows, an upload can still be in the socket long after curl
    // has handed it over. Allow five minutes there without a new byte.
    bool upload = hold::uploadUrl(url);
    if (upload || hold::isFile(url)) {
        set(curl, CURLOPT_TIMEOUT_MS, upload ? 3600000L : 600000L);
        set(curl, CURLOPT_LOW_SPEED_LIMIT, 1L);
        set(curl, CURLOPT_LOW_SPEED_TIME, upload ? 300L : 60L);
    }
    auto streams = withLine([&](auto &line) {
        web.answers.erase(curl);
        line.added(curl, upTime());
        return line.files.added(curl, url, upTime());
    });
    if (streams) {
        auto setAll = (decltype(&curl_multi_setopt))(base + 0x351ea24);
        setAll(multi, CURLMOPT_MAX_CONCURRENT_STREAMS, (long)streams);
        // With more than eight, Studio's curl closes each that is done with its file.
        setAll(multi, CURLMOPT_MAXCONNECTS, 3L * (long)hold::Files::CONNECTIONS);
    }
    return ((CURLMcode (*)(CURLM *, CURL *))(base + 0x351cde8))(multi, curl);
}
// In the place of curl_multi_info_read where Studio takes what has finished, under its lock.
extern "C" CURLMsg *finishedRequest(CURLM *multi, int *left) {
    auto next = (CURLMsg *(*)(CURLM *, int *))(base + 0x351e584);
    auto info = (decltype(&curl_easy_getinfo))(base + 0x350ded8);
    auto remove = (CURLMcode (*)(CURLM *, CURL *))(base + 0x351d498);
    webThread = pthread_self();
    auto given = [&](CURLMsg *done) {
        auto kept = withLine([&](auto &) {
            auto kept = std::move(web.answers[done->easy_handle].kept);
            web.answers.erase(done->easy_handle);
            return kept;
        });
        char *request = nullptr;
        info(done->easy_handle, CURLINFO_PRIVATE, &request);
        for (auto &part : kept) studioTakes(part.first, part.second.data(), part.second.size(), request);
        const char *url = "", *method = "";
        long status = 0;
        info(done->easy_handle, CURLINFO_EFFECTIVE_URL, &url);
        info(done->easy_handle, CURLINFO_EFFECTIVE_METHOD, &method);
        info(done->easy_handle, CURLINFO_RESPONSE_CODE, &status);
        enum { Print = 0, Looks = 5, Trust = 6 };
        static bool distrusts = false;
        bool untrusted = done->data.result == CURLE_PEER_FAILED_VERIFICATION;
        if (hold::hostOf(url) == "apis.roblox.com" && std::exchange(distrusts, untrusted) != untrusted) writeLine(Print, Trust, 0, untrusted ? "" : "yes");
        // The character comes with the default ones. Our driver has the test ask again, see looks.luau.
        if (auto user = done->data.result || status >= 500 ? hold::whoseLooks(url) : 0) writeLine(Print, Looks, 0, std::to_string(user));
        // Studio may give no reason when a place did not get to Roblox.
        if (done->data.result && hold::isUpload(method, url)) printError("The connection broke during an upload to Roblox. It may have arrived all the same.");
        return done;
    };
    auto failed = [&](void *curl, int result) {
        static CURLMsg message;
        message.msg = CURLMSG_DONE;
        message.easy_handle = curl;
        message.data.result = (CURLcode)result;
        return given(&message);
    };
    while (auto done = next(multi, left)) {
        if (done->msg != CURLMSG_DONE) return done;
        auto curl = done->easy_handle;
        const char *url = "", *method = "";
        long status = 0, sent = 0, answer = 0;
        curl_off_t begun = 0; // when the request itself could go out, with the connection there. 0 if it never could
        info(curl, CURLINFO_EFFECTIVE_URL, &url);
        info(curl, CURLINFO_EFFECTIVE_METHOD, &method);
        info(curl, CURLINFO_RESPONSE_CODE, &status);
        info(curl, CURLINFO_REQUEST_SIZE, &sent);
        info(curl, CURLINFO_PRETRANSFER_TIME_T, &begun);
        info(curl, CURLINFO_HTTP_CONNECTCODE, &answer);
        bool refused = answer && answer / 100 != 2;
        // The question to the proxy counts as sent as well.
        hold::Request request{url, hold::does(method, url), sent && begun && !refused, status, refused ? answer : 0};
        hold::Message message{(int)done->msg, curl, (int)done->data.result};
        bool kept = withLine([&](auto &line) {
            line.files.ended(curl);
            return line.keeps(message, request, upTime());
        });
        if (!kept) return given(done);
        remove(multi, curl); // done went with it
    }
    // One that can't go out has failed for good.
    for (auto curl : withLine([](auto &line) { return line.files.late(upTime()); })) {
        long status = 0;
        info(curl, CURLINFO_RESPONSE_CODE, &status);
        if (status) continue;
        remove(multi, curl);
        if (!addRequest(multi, curl)) continue;
        withLine([&](auto &line) { line.files.ended(curl); });
        return failed(curl, CURLE_RECV_ERROR);
    }
    if (auto curl = withLine([](auto &line) { return line.tooLong(upTime()); })) {
        remove(multi, curl);
        withLine([&](auto &line) { line.files.ended(curl); });
        return failed(curl, CURLE_RECV_ERROR);
    }
    hold::Message message;
    bool over;
    while (withLine([&](auto &line) { return line.due(upTime(), message, over); })) {
        if (!over && !addRequest(multi, message.handle)) continue;
        withLine([&](auto &line) {
            line.files.ended(message.handle);
            line.forget(message.handle);
            line.later.forget(message.handle);
        });
        return failed(message.handle, message.result);
    }
    auto news = withLine([](auto &line) { return line.news(upTime()); });
    auto aside = withLine([](auto &line) { return std::exchange(line.aside, {}); });
    enum { Warning = 2, Engine = 4, Trace = 7 };
    if (!news.empty()) writeLine(Warning, Engine, 0, news);
    if (!aside.empty()) writeLine(0, Trace, 0, aside);
    return nullptr;
}
// In the place of curl_multi_remove_handle where Studio gives a request up, under the same lock.
// curl doesn't mind one that it no longer has.
extern "C" CURLMcode cancelRequest(CURLM *multi, CURL *curl) {
    withLine([&](auto &line) {
        line.files.ended(curl);
        line.cancel(curl);
        web.answers.erase(curl);
    });
    return ((CURLMcode (*)(CURLM *, CURL *))(base + 0x351d498))(multi, curl);
}

// The listener is a weak pointer to its service. A message has its kind, who printed it, the
// text and the number of a data model; one with values has them behind that.
extern "C" void *hearLine(unsigned key, char *message, std::weak_ptr<char> &listener, bool values) {
    enum { Sensitive = 4, Engine = 4, Edit = 0, Server = 2, Everybody = 0 };
    auto service = listener.lock();
    auto model = service ? ((std::weak_ptr<char> *)(service.get() + at(0x5124afc, 0x1b8)))->lock() : nullptr;
    auto &kind = *(unsigned *)message;
    auto whose = *(unsigned *)(message + 4), of = *(unsigned *)(message + at(0x5124ac8, 0x74));
    // With --no-plugins we declined this list ourselves. Studio keeps a sensitive line from its
    // LogService, where rbx would take it for an error of the game.
    if (!values && whose == Engine && getenv("RENIUM_NO_PLUGINS") &&
        ((std::string *)(message + 8))->rfind("Failed to load installed plugins from cloud", 0) == 0)
        kind = Sensitive;
    auto side = model ? ((int (*)(void *))(base + 0x497e820))(model.get()) : -1;
    bool mine = of == Everybody ? (side == Edit) != testProgram()
                                : service && service.get()[at(0x5124c44, 0x3f4)] &&
                                      of == *(unsigned *)(service.get() + at(0x5124c50, 0x3f0));
    if (mine && side >= Edit && side <= Server && kind != Sensitive) {
        std::string text;
        if (!values) text = *(std::string *)(message + 8);
        else {
            auto last = *(char **)(message + at(0x5124e74, 0x98) + 8);
            for (auto value = *(char **)(message + at(0x5124e74, 0x98)); value != last; value += at(0x49ca4, 0x50)) {
                if (!text.empty()) text += ' ';
                text += outputValue(value, {}, false);
            }
        }
        if (side == Edit || !isCut(text)) writeLine(kind, whose, side, text);
    }
    return ((void *(*)(unsigned))(base + 0x42d627c))(key);
}

// The names of what lies in Studio's web cache, and the texts it has for its services.
extern "C" void copyText(void *to, const char *from, size_t size) {
    Lasting blocks;
    new (to) std::string(from, size);
}

// Studio keeps plugin action text by place ID even after the test ends.
__attribute__((used)) static std::string actionText(const void *) __asm__("_actionText");
static std::string actionText(const void *action) {
    Lasting blocks;
    return ((decltype(&actionText))(base + 0x106ca3c))(action);
}

// An event of Studio's telemetry, about 2 KB, that waits to be sent with others.
extern "C" void writeText(std::string *to, const char *from, size_t size) {
    Lasting blocks(Lasting::Unsent);
    to->append(from, size);
}

// Studio keeps one "lsc:" key per Solo test. Its first append reserves the
// string that survives Stop, often the last block on a 16 KiB page.
extern "C" std::string *keepKey(std::string *to, const char *from, size_t size) {
    Lasting blocks(Lasting::History);
    return &to->append(from, size);
}

// Leave the recording ids and events available to plugins, without a snapshot
// of the place or listeners collecting its edits. See empty_history on Windows.
static char *editHistory;
static unsigned recordings;
// The snapshot that a plugin's recording needs serves those right after it, too.
constexpr uint64_t keepSnapshot = 2 * NSEC_PER_SEC;
static uint64_t snapshotUsed; // when a recording last began or ended with it, 0 without one
static void enableHistory(char *history, bool on) { ((void (*)(char *, bool))(base + 0x4c96b80))(history, on); }
static void clearHistory(char *history) { ((void (*)(char *))(base + 0x4c9a1cc))(history); }
// Leaves only the state as it is now, and the snapshot.
STUDIO_ENTRY(void, studioForget, (char *history, size_t enabled = at(0x4c96b8c, 0x159)),
             "ldrb w8, [x0, x1]\ncmp w8, #0x1\n" RESUME(historyForgotten));
extern "C" void historyOff(char *history) { // what a script switches on after this is its own
    if (history == editHistory) recordings = 0, snapshotUsed = 0;
    ((void (*)(char *))(base + 0x4c96fa0))(history);
}
extern "C" void emptyHistory(char *history) {
    if (snapshotUsed && history == editHistory) enableHistory(history, false); // after a test
    editHistory = history;
    recordings = 0, snapshotUsed = 0;
    history[at(0x4c96b8c, 0x159)] = 1;
    clearHistory(history);
}
static void tidyHistory() { // in each step of Edit
    if (!snapshotUsed || recordings) return;
    auto history = editHistory;
    if (clockNow() - snapshotUsed > keepSnapshot) {
        enableHistory(history, false);
        emptyHistory(history);
    } else if (*(uint64_t *)(history + at(0x4c98c78, 0x138)) > 1) studioForget(history);
}

// See begin_recording on Windows. The plugin may already have cancelled
// its edit when deferred Luau listeners hear that the recording started.
extern "C" void beginRecording(char *signal, const std::string &name, void *display) {
    auto history = signal - at(0x4c97ab4, 0x1d0);
    if (history == editHistory && name != "Command Bar Run") {
        auto empty = !*(void **)(history + at(0x4c97084, 0xf0));
        if (empty) enableHistory(history, false), enableHistory(history, true);
        if (empty || snapshotUsed) ++recordings, snapshotUsed = clockNow();
    }
    ((decltype(&beginRecording))(base + 0xa18790))(signal, name, display);
}
extern "C" void endRecording(char *signal, const std::string &name, void *display, void *id, void *how, void *more) {
    auto history = signal - at(0x4c981dc, 0x1d8);
    if (history == editHistory && recordings && name != "Command Bar Run" && !--recordings) {
        snapshotUsed = clockNow();
        studioForget(history);
    }
    ((decltype(&endRecording))(base + 0xa175b8))(signal, name, display, id, how, more);
}

// Studio notes which parts have moved when a script runs the edited place itself, and at each waypoint
// meanwhile, and crashed in a history without a waypoint. See parts_noted on Windows.
extern "C" void noteParts(char *history, const void *object) {
    if (*(uint64_t *)(history + at(0x4c98c78, 0x138))) ((decltype(&noteParts))(base + 0x4c99234))(history, object);
}

// While Studio plays a step it refuses all else that changes the history, but not ResetWaypoints. From a script
// that hears of a change it took away the step under way, and Studio crashed. The history is now given up
// right after that step, as in the Windows build (spare.rs).
static thread_local bool stepPlayed;
static thread_local char *givenUp;
extern "C" void forgetHistory(char *history) {
    if (stepPlayed && history[at(0x4c9da40, 0x158)]) givenUp = history;
    else if (history == editHistory && !history[at(0x4c96b8c, 0x159)]) emptyHistory(history);
    else studioForget(history);
}
__attribute__((used)) static std::vector<char *> playRecords(void *) __asm__("_playRecords");
static std::vector<char *> playRecords(void *step) {
    stepPlayed = true;
    return ((decltype(&playRecords))(base + 0x4c9d264))(step);
}
extern "C" uintptr_t walkRecords(void *step, uintptr_t back) { // after a step was played
    auto result = ((decltype(&walkRecords))(base + 0x4c99c44))(step, back);
    stepPlayed = false;
    if (auto history = std::exchange(givenUp, nullptr)) studioForget(history);
    return result;
}

// Studio keeps the name of every flag a test asks for.
extern "C" void countFlag(void *registry, int owner, const void *name, uintptr_t kind, uintptr_t value) {
    Lasting blocks;
    ((decltype(&countFlag))(base + 0x42c8e2c))(registry, owner, name, kind, value);
}

// A block that another thread freed, and a page with nothing left on it, stay
// with the thread they came from until it looks at them. After the last test
// of a series most threads never did. As on Windows, each one that sleeps in
// Studio's condition variable wakes when asked, collects and sleeps on. A
// notification adds one to the value before it wakes anybody, so the second
// wait returns at once if there was one meanwhile. Threads can share a value,
// and one that starts to wait during a round may be woken again by it.
extern "C" int __ulock_wait(uint32_t, void *, uint64_t, uint32_t);
extern "C" int __ulock_wake(uint32_t, void *, uint64_t);
static std::atomic<unsigned> collections;
static std::atomic<bool> asking;
enum { SLEEPERS = 256 };
static std::atomic<void *> sleepers[SLEEPERS];
// Collect this thread's pages and let any thread use the room on the others. Deleting a
// thread's first heap only gives its pages up, the heap stays. The next Lasting makes its own
// again, so leave those alone while one is in use further up.
extern "C" void sharePages() {
    static const auto first = (void *(*)())dlsym(RTLD_DEFAULT, "mi_heap_get_backing");
    static const auto current = (void *(*)())dlsym(RTLD_DEFAULT, "mi_heap_get_default");
    static const auto give = (void (*)(void *))dlsym(RTLD_DEFAULT, "mi_heap_delete");
    if (current() == first())
        for (int kind = 0; kind < Lasting::Count; kind++) give(std::exchange(Lasting::heap(Lasting::Kind(kind)), nullptr));
    give(first());
}
extern "C" void collectWhenAsked() {
    static __thread unsigned seen;
    unsigned asked = collections;
    if (seen == asked) return;
    seen = asked;
    sharePages();
}
extern "C" void askToCollect() {
    asking = true;
    collections++;
    for (auto &sleeper : sleepers)
        // UL_COMPARE_AND_WAIT | ULF_WAKE_ALL | ULF_NO_ERRNO
        if (void *at = sleeper) __ulock_wake(0x1000101, at, 0);
    asking = false;
}
extern "C" int sleepThread(uint32_t operation, void *at, uint64_t value, uint32_t wait) {
    static __thread unsigned place;
    uint64_t until = wait ? clock_gettime_nsec_np(CLOCK_UPTIME_RAW) + wait * 1000ull : 0;
    for (;;) {
        // A second request can arrive while this thread is collecting.
        unsigned asked = collections;
        collectWhenAsked();
        std::atomic<void *> *own = nullptr;
        for (int i = 0; i < SLEEPERS && !own; i++) {
            void *none = nullptr;
            if (sleepers[place].compare_exchange_strong(none, at)) own = &sleepers[place];
            else place = (place + 1) % SLEEPERS;
        }
        bool during = asking;
        int result = asked == collections ? __ulock_wait(operation, at, value, wait) : 0;
        if (own) *own = nullptr;
        if (asked == collections && !during) return result;
        if (wait) {
            uint64_t now = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
            if (now >= until) return -ETIMEDOUT;
            wait = uint32_t((until - now + 999) / 1000);
        }
    }
}

// Studio reads its descriptions of all classes, 9 MB, in every engine as it starts: to say that it
// shows no deprecated objects, as new ones say themselves, to mark one member, and to put the texts
// of its API docs into them, a file of 7 MB. All of that waits for the first who asks for them.
extern "C" bool showDeprecated(void *once, void (*read)(), bool shown) {
    if (!shown && !*(void **)(base + 0xd3e3eb0)) return false;
    ((void (*)(void *, void (*)()))(base + 0x534da0))(once, read);
    return true;
}

[[clang::no_destroy]] static struct {
    uintptr_t gate = 1;
    std::string language;
    std::atomic<uintptr_t> reader; // the frame of the one who describes them
    std::atomic<bool> done;
} descriptions;

extern "C" void loadDocs(void *service, const std::string &language, void *then) {
    {
        StudioLock guard(descriptions.gate);
        if (!descriptions.done) {
            descriptions.language = language;
            return;
        }
    }
    ((decltype(&loadDocs))(base + 0x663e324))(service, language, then);
}

// Studio's function, past the two instructions that lead here instead.
STUDIO_ENTRY(Object, studioDescriptions, (),
             "sub sp, sp, #0x80\nstp x22, x21, [sp, #0x50]\n" RESUME(descriptionsAsked));

// What Studio reads from a file of JSON.
struct Json {
    void *errors[3], *value[7];
    bool ok;
    ~Json() { ((void (*)(Json *))(base + 0x6635700))(this); }
};

static void describeClasses() {
    auto reader = descriptions.reader.load();
    if (reader && calledFrom(reader)) return; // Studio asks for them here as well
    StudioLock guard(descriptions.gate);
    if (descriptions.done) return;
    descriptions.reader = (uintptr_t)__builtin_frame_address(0);
    auto all = studioDescriptions();
    auto member = *(void **)(base + 0xc724110);
    if (member) member = ((void *(*)(void *, void *))(base + 0x7280734))(all.get(), member);
    auto mark = *(void ****)(*(char **)(base + 0xcd720b0) + at(0x4645db8, 0xb8));
    bool yes = true;
    if (member) ((void (*)(void *, void *, const bool *))(*mark)[5])(mark, member, &yes);
    std::string text;
    if (!descriptions.language.empty()) @autoreleasepool {
        // Studio, too, takes the English ones where a language has none.
        for (auto &language : {descriptions.language, std::string("en-us")}) {
            auto path = [NSBundle.mainBundle.resourcePath stringByAppendingFormat:@"/content/api_docs/%s.json", language.c_str()];
            auto file = [NSData dataWithContentsOfFile:path options:NSDataReadingMappedAlways error:nil];
            text.assign((const char *)file.bytes, file.length);
            if (!text.empty()) break;
        }
    }
    if (!text.empty()) {
        Json json = ((Json (*)(const std::string &))(base + 0x6633c30))(std::exchange(text, {}));
        if (json.ok) {
            // Not Studio's whole step: that asks for the descriptions as well, and waits for whoever does so already.
            auto docs = ((Object (*)(const void *))(base + 0x664906c))(json.value);
            ((void (*)(void *, uintptr_t, const Object *))(base + 0x727fc1c))(all.get(), base + 0x203b9f0, &docs);
        }
    }
    descriptions.done = true;
}

extern "C" void giveDescriptions(Object *out) {
    if (!descriptions.done) describeClasses();
    new (out) Object(studioDescriptions());
}

// Roblox sends the settings of all its programs, and Studio knows less than half of them. For each
// of the other 22,000 it keeps an object, its name and its value: 4 MB in every process. As in
// crates/renium-backend/src/unknown.rs only the hash of the name and the value stay, equal ones
// once, and Studio sets one as it always did when it looks for the name. All of this happens with
// the lock of the settings held.
constexpr uint32_t GIVEN = ~0u;
[[clang::no_destroy]] static struct {
    std::vector<uint64_t> names;    // hashes, in the first free place from their own
    std::vector<uint32_t> values;   // where each has its value, or GIVEN
    std::vector<uint32_t> equal;    // the values by their own hashes
    std::string text;               // each value: who set it, its kind, whether to tell, itself, NUL
    size_t count, different;

    static uint64_t hash(std::string_view text) { return std::hash<std::string_view>()(text) | 1; }
    template<class Same> static size_t place(size_t size, uint64_t hash, Same same) {
        for (size_t i = hash >> 1;; ++i)
            if (same(i % size)) return i % size;
    }
    size_t find(uint64_t name) const {
        return place(names.size(), name, [&](size_t i) { return !names[i] || names[i] == name; });
    }
    std::string_view value(uint32_t at) const { return {&text[at], 3 + strlen(&text[at + 3])}; }
    uint32_t keep(const std::string &value) {
        if (equal.size() * 3 <= different * 4) {
            std::vector<uint32_t> was(std::max<size_t>(4096, equal.size() * 2));
            was.swap(equal);
            for (auto at : was)
                if (at) equal[place(equal.size(), hash(this->value(at)), [&](size_t i) { return !equal[i]; })] = at;
        }
        if (text.empty()) text.push_back(0);
        auto &at = equal[place(equal.size(), hash(value), [&](size_t i) { return !equal[i] || this->value(equal[i]) == value; })];
        if (!at) {
            at = text.size();
            text.append(value).push_back(0);
            ++different;
        }
        return at;
    }
    void add(uint64_t name, const std::string &value) {
        if (names.size() * 7 <= count * 8) {
            std::vector<uint64_t> names(std::max<size_t>(32768, this->names.size() * 2));
            std::vector<uint32_t> values(names.size());
            names.swap(this->names);
            values.swap(this->values);
            for (size_t i = 0; i < names.size(); ++i)
                if (names[i]) this->values[find(names[i])] = values[i], this->names[find(names[i])] = names[i];
        }
        auto i = find(name);
        count += !names[i];
        names[i] = name;
        values[i] = keep(value);
    }
} unknown;

// Studio's functions, past the instructions that lead here instead.
STUDIO_ENTRY(bool, studioSetting, (void *, const std::string &, const std::string &, int, int, bool),
             "sub sp, sp, #0xf0\nstp x28, x27, [sp, #0x90]\n" RESUME(settingChanged));
STUDIO_ENTRY(void *, studioSearch, (void *, const std::string &),
             "stp x26, x25, [sp, #-0x50]!\n" RESUME(settingSought));

static void giveSetting(void *settings, const std::string &name) {
    if (!unknown.count) return;
    auto i = unknown.find(unknown.hash(name));
    if (!unknown.names[i] || unknown.values[i] == GIVEN) return;
    // The first test looks for 2,300 of them, and they stay until exit.
    Lasting blocks;
    std::string value(unknown.value(std::exchange(unknown.values[i], GIVEN)));
    studioSetting(settings, name, value.substr(3), value[0], value[1], value[2]);
}

extern "C" void findSetting(char *settings, const std::string &name, uintptr_t from) {
    // One function searches them without their lock.
    auto lock = from == base + 0x42ca854 || from == base + 0x42caae4 ? settings + at(0x42c7c88, 0x28) : nullptr;
    if (lock) ((void (*)(void *))(base + 0x2f24b14))(lock);
    giveSetting(settings, name);
    if (lock) ((void (*)(void *))(base + 0x2f24be8))(lock);
}

// Studio sets something, and answers whether it knew the name.
extern "C" bool changeSetting(void *settings, const std::string &name, const std::string &value, int by, int kind, bool tell, uintptr_t from) {
    // One with a "_" may be the filter of another. And Studio changes those by 2 all at once.
    if (from == base + 0x42c7cbc && settings == *(void **)(base + 0xd264a00) && by != 2 && name.find('_') == name.npos && value.find('\0') == value.npos) {
        auto hash = unknown.hash(name);
        auto i = unknown.count ? unknown.find(hash) : 0;
        std::string kept{(char)by, (char)kind, (char)tell};
        kept += value;
        if (unknown.count && unknown.names[i] && unknown.values[i] != GIVEN) {
            if (unknown.value(unknown.values[i]) == kept) return true;
        } else if (!studioSearch(settings, name)) {
            unknown.add(hash, kept);
            return false;
        }
    }
    giveSetting(settings, name);
    return studioSetting(settings, name, value, by, kind, tell);
}

// Studio tells a tap, a long press and a swipe apart by the time at which it
// sees the finger, once a frame. While a test plays input, this clock stops
// where a busy computer falls behind, as crates/renium-backend/src/touch.rs
// describes. The seven calls that come here are all in the touch service.
static struct TouchClock {
    std::mutex lock;
    double real = 0, shown = 0, till = INFINITY;
    static double now() { return ((double (*)())(base + 0x42e8e5c))(); }
    double at(double time) { return fmin(shown + time - real, till); }
} touch;
extern "C" double touchTime() {
    std::lock_guard<std::mutex> guard(touch.lock);
    return touch.at(touch.now());
}
static void allowTouch(double seconds) {
    if (lacks("allowTouch")) return;
    std::lock_guard<std::mutex> guard(touch.lock);
    double time = touch.now(), shown = touch.at(time);
    // Two players can have input at once. The longer wait counts.
    touch.till = isinf(touch.till) ? shown + seconds : fmax(touch.till, shown + seconds);
    touch.real = time;
    touch.shown = shown;
}
// mac.luau allows time with an os.date of 2^60 and more, in steps a Luau number
// can hold. No calendar has it. At 2^61 the plugin asks whether the server
// had a list of waiting threads before the player left.
// +512 checks for new waiting threads. +1024 refreshes the snapshot before a departure.
static struct tm *touchDate(const time_t *time, struct tm *out) {
    if (*time < 1ll << 60) return gmtime_r(time, out);
    if (*time == (1ll << 61) + 1024) {
        // A teleport starts a new server without a new Play. Its first
        // snapshot replaces the old server's, even after its last save.
        lastScripts = Last::Join;
        return nullptr;
    }
    if (*time == 1ll << 61 || *time == (1ll << 61) + 512) {
        auto state = lastScripts.load();
        if (*time == 1ll << 61) {
            if (state == Last::Joined) lastScripts = Last::Ready;
            else if (state != Last::Ready) return nullptr;
        } else if (state != Last::Done) {
            if (state == Last::Ready) lastScripts = Last::Check;
            return nullptr;
        }
        time_t epoch = 0;
        return gmtime_r(&epoch, out);
    }
    int64_t steps = (*time - (1ll << 60)) / 256;
    allowTouch(steps ? (steps - 1) / 1e6 : INFINITY);
    return nullptr;
}
__attribute__((used, section("__DATA,__interpose")))
static const struct { decltype(&touchDate) use, orig; } dates = {touchDate, gmtime_r};

// As in shapes.rs. Studio converts the collision shapes that an older one saved
// mesh after mesh, and a shape again for every mesh that has it. Convert each
// once and on several threads. Studio's own walk then takes what is ready.
using Weight = std::array<float, 13>; // mass, centre and inertia
using Shape = std::pair<const std::string *, bool>; // whether the mesh has no weight
struct Ready { std::string text; Weight weight; bool good; };
struct Shapes {
    std::vector<Shape> old;
    std::vector<Ready> ready;
    uintptr_t frame; // of the walk
};
static std::mutex shapesGuard;
static std::vector<const Shapes *> shapes;

std::string convertShape(const std::string &old, Weight *weight) __asm__("_convertShape");
std::string convertShape(const std::string &old, Weight *weight) {
    const Shapes *mine = nullptr;
    {
        std::lock_guard<std::mutex> hold(shapesGuard);
        for (auto walk : shapes) if (calledFrom(walk->frame)) mine = walk;
    }
    if (mine) {
        auto &all = mine->old;
        Shape key{&old, weight != nullptr};
        auto at = std::lower_bound(all.begin(), all.end(), key);
        if (at != all.end() && *at == key) {
            auto &shape = mine->ready[at - all.begin()];
            if (shape.good) {
                if (weight) *weight = shape.weight;
                return shape.text;
            }
        }
    }
    return ((decltype(&convertShape))(base + 0x3b68dd4))(old, weight);
}
static void findShape(Shapes *found, char *const *mesh) {
    auto data = ((void *(*)(char *))(base + 0x46b1d0))(*mesh + at(0x46b1d0, 0x1c8));
    auto old = ((const std::string *(*)(void *))(base + 0x42e2648))(data);
    if (old->empty()) return;
    auto header = ((uint64_t (*)(const char *, size_t, bool))(base + 0x3b645c4))(old->data(), old->size(), false);
    // The same shapes as Studio converts: valid, no block, versions 3 to 7.
    if ((header & 0x101) == 1 && (header >> 32) - 3 < 5)
        found->old.push_back({old, !((bool (*)(char *))(base + 0x36b900))(*mesh)});
}
extern "C" void convertShapes(void *root, void *visitor) {
    static const auto visit = findShape;
    auto each = (void (*)(void *, void *))(base + 0x4eb07bc);
    Shapes found;
    struct { Shapes *to; void *room[2]; decltype(&visit) call; } mine = {&found, {}, &visit};
    each(root, &mine);
    auto &old = found.old;
    std::sort(old.begin(), old.end());
    old.erase(std::unique(old.begin(), old.end()), old.end());
    if (old.empty()) return each(root, visitor);
    found.ready.resize(old.size());
    auto from = old.data();
    auto to = found.ready.data();
    auto count = old.size();
    // Not on this thread, which a task of Studio's can leave in the middle of it.
    auto done = dispatch_semaphore_create(0);
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        dispatch_apply(count, DISPATCH_APPLY_AUTO, ^(size_t i) {
            // Studio throws at a damaged one. Its own walk comes to that and knows what to do.
            try {
                to[i].text = convertShape(*from[i].first, from[i].second ? &to[i].weight : nullptr);
                to[i].good = true;
            } catch (...) {}
        });
        dispatch_semaphore_signal(done);
    });
    dispatch_semaphore_wait(done, DISPATCH_TIME_FOREVER);
    dispatch_release(done);
    found.frame = (uintptr_t)__builtin_frame_address(0);
    struct Walk {
        const Shapes *own;
        explicit Walk(const Shapes *s) : own(s) {
            std::lock_guard<std::mutex> hold(shapesGuard);
            shapes.push_back(own);
        }
        ~Walk() {
            std::lock_guard<std::mutex> hold(shapesGuard);
            shapes.erase(std::find(shapes.begin(), shapes.end(), own));
        }
    } walk(&found);
    each(root, visitor);
}

// SetPackageVersion leaves the callback for the end of its request empty, and Studio calls that one
// and ends when Roblox does not give out the version. Put one there that does nothing, and tell
// whoever asked for the version why, as the method does with its other errors.
__attribute__((used)) static std::string refuseVersion(const void *, char *) __asm__("_refuseVersion");
static std::string refuseVersion(const void *answer, char *request) {
    // A callback's last word leads to its methods. A 2 in it says that no memory is to be freed.
    auto methods = [](char *callback) -> uintptr_t & { return *(uintptr_t *)(callback + at(0x17f00, 0x18)); };
    auto reason = ((std::string (*)(const void *))(base + 0x5989c38))(answer);
    auto end = request + at(0x7dde65c, 0x48), done = request + at(0x7dde6ac, 0x28);
    if (methods(end) > 7) return reason;
    static void (*const nothing[])(void *) = {[](void *) {}};
    methods(end) = (uintptr_t)nothing | 2;
    if (methods(done) < 8 || *(uintptr_t *)(methods(done) & ~uintptr_t(7)) != base + 0x7dd3fb0) return reason;
    auto asked = *(char **)done, failed = asked + at(0x7dd411c, 0x20);
    if (methods(failed) < 8) return reason;
    std::string told;
    @autoreleasepool {
        auto text = string(*(const Array *)(asked + at(0x7dd40b0, 0x40)));
        told = [text stringByReplacingOccurrencesOfString:@"%1" withString:@(reason.c_str())].UTF8String;
    }
    // Not in the pool: a pool belongs to a thread, and a task that waits can go on on another.
    ((void (*)(void *, const std::string &))(base + 0x29a9c))(failed, told);
    return reason;
}

// Ordinary calls to the Qt import keep their arguments and return storage.
extern "C" {
uintptr_t shapeConverted = base + 0x36d774;
uintptr_t scriptsRead = base + 0x179684;
uintptr_t shapesWalked = base + 0x4eb0664;
uintptr_t reniumViewCaller = base + 0x2a6d930;
uintptr_t buttonLoaded = base + 0x63c430c;
uintptr_t labelLoaded = base + 0x63c55a8;
uintptr_t captureAsync = base + 0x62efbac;
uintptr_t captureScreenshot = base + 0x62f15b4;
uintptr_t captureRequest = base + 0x62f4bc4;
uintptr_t breakpointEnded = base + 0x7ab42b8;
uintptr_t displayEnded = base + 0x7a3009c;
uintptr_t cloneEnded = base + 0x7ac6564;
uintptr_t debuggerSide = base + 0x7aadd20;
uintptr_t serverSide = base + 0x7a85a44;
uintptr_t childAdded = base + 0x83c0ca4;
uintptr_t childRemoved = base + 0x83ca67c;
uintptr_t indicatorLinked = base + 0x15c1e1c;
uintptr_t propertyChanged = base + 0x497fe88;
uintptr_t recoveryCompared = base + 0x1871940;
uintptr_t modeChecked = base + 0x18649a0;
uintptr_t comparisonMade = base + 0x18718d8;
uintptr_t localSaved = base + 0x186cfa8;
uintptr_t saveWritten = base + 0x187dd70;
uintptr_t testAsked = base + 0x2372498;
uintptr_t testAlone = base + 0x2373c44;
uintptr_t testMade = base + 0x82a0cf8;
uintptr_t modeChanged = base + 0x6960dd8;
uintptr_t modeReceived = base + 0x69bd188;
uintptr_t characterLeft = base + 0x6af0bdc;
uintptr_t characterCame = base + 0x6af0ca0;
uintptr_t characterLeftAnew = base + 0x6af0bcc;
uintptr_t characterCameAnew = base + 0x6af0c8c;
uintptr_t modeChangedAnew = base + 0x6af2950;
uintptr_t serverSaved = base + 0x1e73f18;
uintptr_t workerSaved = base + 0x1877390;
uintptr_t copySaved = base + 0x187741c;
uintptr_t objectAdded = base + 0x498034c;
uintptr_t objectRemoving = base + 0x4980518;
uintptr_t parentSet = base + 0x2fd6be4;
uintptr_t parentChecked = base + 0x2fd64c0;
uintptr_t parentGiven = base + 0x2fd70cc;
uintptr_t parentGivenNow = base + 0x2fd7158;
uintptr_t parentAssigned = base + 0x2fd71ec;
uintptr_t parentTaken = base + 0x2fd8a60;
uintptr_t parentLoaded = base + 0x2fde95c;
uintptr_t leavesTold = base + 0x2fd6754;
uintptr_t childLeaves = base + 0x2fd8894;
uintptr_t comesTold = base + 0x2fd6b98;
uintptr_t listenersAsked = base + 0x2fd8684;
uintptr_t childPlaced = base + 0x62bacbc;
uintptr_t childPlaced1 = base + 0x62bbc90;
uintptr_t childPlaced2 = base + 0x62bcc68;
uintptr_t childPlaced3 = base + 0x62bdc40;
uintptr_t eventHeard = base + 0x474026c;
uintptr_t argumentsHeard = base + 0x4742df8;
uintptr_t eventAwaited = base + 0x473f0c8;
uintptr_t waitPutOff = base + 0x473f2d0;
uintptr_t changedInParallel = base + 0x2f70844;
uintptr_t planCancelled = base + 0x715ef6c;
uintptr_t planEnded = base + 0x715ef70; // only the earlier tail call
uintptr_t blockCast = base + 0x3824d0;
uintptr_t blockCastEnded = base + 0x3824d4;
uintptr_t groundSearched = base + 0x3810e4;
uintptr_t cellsCounted = base + 0x513a0b8;
uintptr_t markersRead = base + 0x5c1d948;
uintptr_t wayAsked = base + 0x138c4b8;
uintptr_t wayAskedAnew = base + 0x1399210;
uintptr_t changeTold = base + 0x2f6f068;
uintptr_t nodeLaidOut = base + 0x62c71b0;
uintptr_t nodePlaced = base + 0x62c6204;
uintptr_t pageCame = base + 0x62cdb3c;
uintptr_t pageWent = base + 0x62cdb68;
uintptr_t terrainChanged = base + 0x513cb3c;
uintptr_t ribbonRegistered = base + 0x2a203c4;
uintptr_t buttonEnabled = base + 0x85549f4;
uintptr_t buttonFlags = base + 0x8554b28;
uintptr_t buttonLabel = base + 0x8554d48;
uintptr_t actionAdded = base + 0x854f340;
uintptr_t actionEnabled = base + 0x854fa84;
uintptr_t actionShown = base + 0x854fac8;
uintptr_t actionChecked = base + 0x854fb0c;
uintptr_t actionShortcut = base + 0x854fbb4;
uintptr_t actionRenamed = base + 0x854fc10;
uintptr_t chatArguments = base + 0x46e3934;
uintptr_t firstMovedPart = base + 0xd34b48;
uintptr_t heartbeat = base + 0x518d84c;
uintptr_t physicsStepped = base + 0x518d034;
uintptr_t viewStepped = base + 0x8598a7c;
uintptr_t worldListed = base + 0x37afc4;
uintptr_t worldLeft = base + 0x37b03c;
uintptr_t spawnLeft = base + 0x3614c8;
uintptr_t documentMade = base + 0x81c41f0;
uintptr_t tasksFlushed = base + 0x4976454;
uintptr_t tasksOfPlace = base + 0x50fdcf8;
uintptr_t tasksOfNone = base + 0x50fdd20;
uintptr_t playerProfiled = base + 0x4848474;
uintptr_t terrainQueued = base + 0x69eb288;
uintptr_t terrainResumed = base + 0x69ebc08;
uintptr_t terrainMeasured = base + 0x6a30f38;
uintptr_t terrainBuilt = base + 0x5588d20;
uintptr_t pictureAnswered = base + 0x53b4798;
uintptr_t pictureRetried = base + 0x55f5284;
uintptr_t debuggerStops = base + 0x477675c;
uintptr_t debuggerGoesOn = base + 0x477bdbc;
uintptr_t debuggerStopped = base + 0x477be9c;
uintptr_t debuggerConnected = base + 0x477de0c;
uintptr_t debuggerAnswers = base + 0x477e478;
uintptr_t fileCounted = base + 0x640e0;
uintptr_t fileAsked = base + 0x64160;
uintptr_t filesSought = base + 0x5471c68;
uintptr_t terrainPrepared = base + 0x54bc140;
uintptr_t terrainListed = base + 0x5588d04;
uintptr_t partTried = base + 0x217e3c;
uintptr_t tabOpened = base + 0x1f09be4;
uintptr_t tabOpenedAtOnce = base + 0x231bc9c;
uintptr_t tabOpenedAtLine = base + 0x8482a4c;
uintptr_t scriptSought = base + 0x8473058;
uintptr_t documentSought = base + 0x8282a08;
uintptr_t uploadsLeft = base + 0x186f60c;
uintptr_t uploadsLeftAtOnce = base + 0x18798b8;
uintptr_t uploadsLeftLater = base + 0x1879930;
uintptr_t uploadsEnded = base + 0x5153e20;
uintptr_t uploadsForgotten = base + 0x5153f3c;
uintptr_t unionKeyed = base + 0x336970;
uintptr_t rowCut = base + 0x5472ac;
uintptr_t partPosed = base + 0x5bee320;
uintptr_t bonePosed = base + 0x5bedc14;
uintptr_t meshShaped = base + 0x3b68408;
uintptr_t firstPartFound = base + 0x5ba7b4c;
uintptr_t secondPartFound = base + 0x5ba7b5c;
uintptr_t jointsLeft = base + 0x234800;
uintptr_t jointCleared = base + 0x234868;
uintptr_t jointPartLeft = base + 0x234914;
uintptr_t jointsEntered = base + 0x234818;
uintptr_t jointPartEntered = base + 0x234938;
uintptr_t partsFell = base + 0x523413c;
uintptr_t summariesTold = base + 0x5234178;
uintptr_t sweepStarted = base + 0x49af568;
uintptr_t placeGiven = base + 0x562dbac;
uintptr_t labelRenewed = base + 0x55ec4e0;
uintptr_t materialRenewed = base + 0x55eddc8;
uintptr_t partReached = base + 0x4fccc0;
uintptr_t partsOver = base + 0x4fce30;
uintptr_t airAsked = base + 0x1d8c1b4;
uintptr_t airAskedLater = base + 0x1d8c1d8;
uintptr_t flagsCounted = base + 0x42d0f14;
uintptr_t resultHere = base + 0x82a026c;
uintptr_t resultSent = base + 0x82a3b88;
uintptr_t docksRestored = base + 0x2a44270;
uintptr_t breakpointMet = base + 0x46c907c;
uintptr_t stepMade = base + 0x46c92ec;
uintptr_t breakpointPassed = base + 0x46ca070;
uintptr_t errorMet = base + 0x46c6388;
uintptr_t errorCaught = base + 0x46ca510;
uintptr_t scriptStands = base + 0x483f048;
uintptr_t scriptGoesOn = base + 0x483f108;
uintptr_t partTouches = base + 0x217ea8;
uintptr_t dragMoves = base + 0x70528b4;
uintptr_t dragOver = base + 0x7052700;
uintptr_t frameDragMoves = base + 0x706a498;
uintptr_t frameDragOver = base + 0x706a72c;
uintptr_t dragEnds = base + 0x706d8f0;
uintptr_t dragMoved = base + 0x706f968;
uintptr_t dragTurns = base + 0x706fccc;
uintptr_t dragTurnMoves = base + 0x706fcdc;
uintptr_t dragTurned = base + 0x706fcf8;
uintptr_t selectorsNot = base + 0x49edbe8;
uintptr_t selectorsNear = base + 0x49edff4;
uintptr_t selectorsHas = base + 0x49ee114;
uintptr_t frameDragged = base + 0x706a4b0;
uintptr_t frameSet = base + 0x706f964;
uintptr_t frameTurned = base + 0x706fcf4;
uintptr_t referenceAsked = base + 0x706a664;
uintptr_t jobNamed = base + 0x49a6658;
uintptr_t jobEnds = base + 0x49a6d4c;
uintptr_t operandOpened = base + 0x49a72fc;
uintptr_t operandRead = base + 0x49a7304;
uintptr_t joinTimed = base + 0x3b6b7d8;
uintptr_t inputSelects = base + 0x589a3a0;
uintptr_t inputSelectsOn = base + 0x589a3e0;
uintptr_t inputSelectsAgain = base + 0x589a4b4;
uintptr_t stickSelects = base + 0x58a1188;
uintptr_t scriptSelects = base + 0x63aa1e4;
uintptr_t keySelects = base + 0x58a0ea0;
uintptr_t goneSelects = base + 0x63a9330;
uintptr_t placeShowsModal = base + 0x523bb84;
uintptr_t otherShowsModal = base + 0x523bbac;
uintptr_t looksEnd = base + 0x5dd40d0;
uintptr_t humanoidCame = base + 0x5d5b16c;
uintptr_t humanoidNamed = base + 0x5d5b190;
uintptr_t worldAsked = base + 0x5d5b19c;
uintptr_t humanoidTaken = base + 0x5d5b1e0;
uintptr_t movedByJoints = base + 0x383b20;
uintptr_t animatorsMove = base + 0x51872f0;
uintptr_t animatorsMoveFirst = base + 0x5188800;
uintptr_t animatorsMoveLast = base + 0x5188dac;
uintptr_t goneSelectsFirst = base + 0x63a9370;
uintptr_t pageFound = base + 0x62d47b4;
uintptr_t pageJumps = base + 0x62d33d0;
uintptr_t timingOver = base + 0x3ec80;
uintptr_t rightsAsked = base + 0x48035a8;
uintptr_t updatingLayer = base + 0x63853dc;
uintptr_t atPoint = base + 0x638c31c;
uintptr_t inCircle = base + 0x638c62c;
uintptr_t measuringLabel = base + 0x63b82e0;
uintptr_t measuringButton = base + 0x63bc3e4;
uintptr_t measuringBox = base + 0x63f5bb0;
uintptr_t textQueued = base + 0x6388344;
uintptr_t dataReceived = base + 0x4f40470;
uintptr_t dataSent = base + 0x4f404ec;
uintptr_t physicsReceived = base + 0x4f405bc;
uintptr_t physicsSent = base + 0x4f406d8;
uintptr_t physicsReceivedOther = base + 0x4f405ec;
uintptr_t physicsSentOther = base + 0x4f40708;
uintptr_t labelLayout = base + 0x6388838;
uintptr_t labelMeasured = base + 0x63b8308;
uintptr_t buttonMeasured = base + 0x63bc40c;
uintptr_t boxMeasured = base + 0x63bff48;
uintptr_t letterPressed = base + 0x63f7048;
uintptr_t letterMoved = base + 0x63f7e74;
uintptr_t letterMovedNext = base + 0x63f7ee0;
uintptr_t letterMovedLast = base + 0x63f7fbc;
uintptr_t letterTouched = base + 0x63f876c;
uintptr_t linePressed = base + 0x63f7118;
uintptr_t lineMoved = base + 0x63f8044;
uintptr_t lineMovedNext = base + 0x63f819c;
uintptr_t lineMovedLast = base + 0x63f82b4;
uintptr_t lineTouched = base + 0x63f8a40;
uintptr_t lineAsked = base + 0x63f915c;
uintptr_t boundsRequest = base + 0x6402a50;
uintptr_t boundsLoaded = base + 0x64072ac;
uintptr_t textureRequest = base + 0x681c8;
uintptr_t imageRequested = base + 0x682a8;
uintptr_t packSucceeded = base + 0x449f408;
uintptr_t packFailed = base + 0x449f478;
uintptr_t propsSucceeded = base + 0x449fc5c;
uintptr_t propsFailed = base + 0x449fccc;
uintptr_t sampleFilled = base + 0x3b21440;
uintptr_t pointsMade = base + 0x4678c34;
uintptr_t pointsDropped = base + 0x4678f80;
uintptr_t pointsDeleted = base + 0x4678fcc;
uintptr_t moduleFinished = base + 0x47fd08c;
uintptr_t sumsMade = base + 0x69559e0;
uintptr_t sumsMadeThere = base + 0x6acf348;
uintptr_t tableFilled = base + 0xe00a34;
uintptr_t tableChanged = base + 0xe00778;
uintptr_t entrySought = base + 0xe01e10;
uintptr_t keySought = base + 0xe01860;
uintptr_t sourceSought = base + 0xe01270;
uintptr_t contextSought = base + 0xe078fc;
uintptr_t entriesAsked = base + 0xe01fa4;
uintptr_t entriesTaken = base + 0xe04c38;
uintptr_t entriesWritten = base + 0xe05c48;
uintptr_t entriesMerged = base + 0xe081c4;
uintptr_t textAsked = base + 0xe008dc;
uintptr_t tablesSwapped = base + 0xe05628;
uintptr_t tableEmptied = base + 0xe056a0;
uintptr_t sampleDropped = base + 0x3b063b8;
uintptr_t fontFile = base + 0x5378a4;
uintptr_t typesetterClosed = base + 0x540df0;
uintptr_t itemsInserted = base + 0x7922e54;
uintptr_t stackReturned = base + 0x2f3c138;
uintptr_t flagCounted = base + 0x42c9058;
uintptr_t touchFirst = base + 0x58bcfa0;
uintptr_t touchLast = base + 0x58beb34;
uintptr_t threadSleeps = base + 0x2f28390;
uintptr_t textsRead = base + 0x7441530;
uintptr_t memberMarked = base + 0x4645d44;
uintptr_t deprecatedShown = base + 0x7349c7c;
uintptr_t descriptionsAsked = base + 0x727fc64;
uintptr_t settingChanged = base + 0x42c3e94;
uintptr_t settingSought = base + 0x2d52c;
uintptr_t docsLoaded = base + 0x203b748;
uintptr_t stackMapped = base + 0x2f3b6bc;
uintptr_t versionAsked = base + 0x312edf8;
uintptr_t bodyMade = base + 0x2036a4;
uintptr_t answerAwaited = base + 0xebc1c8;
uintptr_t answerAwaitedThere = base + 0xebc1f4;
uintptr_t camerasListed = base + 0x3cd0cf0;
uintptr_t camerasListedLater = base + 0x3cd0f68;
uintptr_t sourceMade = base + 0x8172f74;
uintptr_t settingsURLMade = base + 0x7423298;
uintptr_t historyOpened = base + 0x1562ddc;
uintptr_t historyStarted = base + 0x1563a10;
uintptr_t historyResumed = base + 0x1563a98;
uintptr_t historySwitched = base + 0x4c96bc8;
uintptr_t partsNotedAtWaypoint = base + 0x4c97f78;
uintptr_t partsNotedAsNamed = base + 0x4c98d38;
uintptr_t partsNotedAtRun = base + 0x4c9de14;
uintptr_t recordingBegun = base + 0x4c97ac4;
uintptr_t recordingCancelled = base + 0x4c981f8;
uintptr_t recordingCommitted = base + 0x4c98444;
uintptr_t recordingAppended = base + 0x4c986f8;
uintptr_t stepUndone = base + 0x4c99a5c;
uintptr_t stepRedone = base + 0x4c9d154;
uintptr_t historyForgotten = base + 0x4c98c58;
uintptr_t changeWalked = base + 0x4c98158;
uintptr_t redoWalked = base + 0x4c9d80c;
uintptr_t undoWalked = base + 0x4c9dc14;
uintptr_t contextMade = base + 0x18020;
uintptr_t propertyMade = base + 0x7a10d98;
uintptr_t propertyCounted = base + 0x7a10db0;
uintptr_t propertyListed = base + 0x7a110ac;
uintptr_t messageSent = base + 0x73b736c;
uintptr_t scriptsStepped = base + 0x47d5f68;
uintptr_t scriptsWatched = base + 0x482d384;
uintptr_t scriptStopped = base + 0x482d564;
uintptr_t testStopped = base + 0x2954af8;
uintptr_t sessionChanged = base + 0x46184d8;
uintptr_t messageKept = base + 0x51262f0;
uintptr_t linePrinted = base + 0x5124a8c;
uintptr_t valuesPrinted = base + 0x5124ddc;
uintptr_t addressNoted = base + 0x391d5e0;
uintptr_t drawingNoted = base + 0x5452b2c;
uintptr_t stepNoted = base + 0x44cc8d4;
uintptr_t inputMade = base + 0x75b8d64;
uintptr_t actionNamed = base + 0x854f414;
uintptr_t actionCopied = base + 0x854f444;
uintptr_t stepListed = base + 0x44cc8f0;
uintptr_t motionKept = base + 0x25a118;
uintptr_t requestAllocates = base + 0x33f697c;
uintptr_t connectionAllocates = base + 0x33f7dec;
uintptr_t requestTaken = base + 0x33f8240;
uintptr_t requestTakenLater = base + 0x33f84a8;
uintptr_t requestLeft = base + 0x33f496c;
uintptr_t requestAdded = base + 0x33f46b0;
uintptr_t creatorRead = base + 0x6a12280;
uintptr_t chatRead = base + 0x6a1233c;
uintptr_t linkedAsked = base + 0x4747d18;
uintptr_t linkedGiven = base + 0x4747e4c;
uintptr_t linkedGivenLater = base + 0x4748d58;
uintptr_t linkedInFile = base + 0x4b42740;
uintptr_t linkedInText = base + 0x4b42e28;
uintptr_t linkedInCopy = base + 0x4b43228;
uintptr_t linkedInServer = base + 0x838e2fc;
uintptr_t linkedInClient = base + 0x838e5c8;
uintptr_t linkedInBoth = base + 0x838e8e8;
uintptr_t placesAsked = base + 0x33b7cb4;
uintptr_t urgentPlacesAsked = base + 0x33b7cc4;
uintptr_t fontAllocates = base + 0x38697f0;
uintptr_t resultKept = base + 0x51256ac;
uintptr_t textCached = base + 0x33af258;
uintptr_t textStored = base + 0x2fbd110;
uintptr_t eventWritten = base + 0x3669bbc;
uintptr_t keyAppended = base + 0x6707140;
uintptr_t fieldsCopied = base + 0x3687b24;
uintptr_t furtherCopied = base + 0x3687b30;
uintptr_t countsCopied = base + 0x36884f8;
uintptr_t counterMade = base + 0x3684ae4;
uintptr_t counterHeld = base + 0x3684740;
uintptr_t pointMade = base + 0x368924c;
uintptr_t counterNamed = base + 0x3684b10;
uintptr_t pointNamed = base + 0x3687b18;
uintptr_t statNamed = base + 0x3687f08;
uintptr_t resultListed = base + 0x477cb74;
uintptr_t jsonClosed = base + 0x42eb914;
uintptr_t storageOpened = base + 0x308494c;
uintptr_t storageWritten = base + 0x3084a94;
uintptr_t storageFailed = base + 0x3084b20;
uintptr_t taskRun = base + 0x864bff0;
uintptr_t scriptCompiled = base + 0x474953c;
uintptr_t scriptLoaded = base + 0x474958c;
uintptr_t moduleLoaded = base + 0x480122c;
uintptr_t settingsRead = base + 0x3248;
uintptr_t updatingDetails = base + 0x863bfbc;
uintptr_t leavingLoop = base + 0xb438;
uintptr_t loopEnded = base + 0x3a4c;
uintptr_t settingsFetched = base + 0x256c340;
uintptr_t textPut = base + 0x17720;
uintptr_t treeAsked = base + 0x1875978;
uintptr_t treeWritten = base + 0x18759b0;
uintptr_t childrenMade = base + 0x4bae978;
uintptr_t modulesCleared = base + 0x2f7ebd4;
uintptr_t textResized = base + 0x7d96714;
uintptr_t gridRegistered = base + 0x1cb7b5c;
uintptr_t chunkHeader = base + 0x4b75960;
uintptr_t headRead = base + 0x4b769fc;
uintptr_t objectsRead = base + 0x4b9a9f4;
uintptr_t objectsChecked = base + 0x4b9a428;
uintptr_t patchRead = base + 0x1892c8;
uintptr_t toolRead = base + 0x8509d68;
uintptr_t childTold = base + 0x2fd6bac;
uintptr_t descendantTold = base + 0x2fde9f4;
uintptr_t modelCounted = base + 0x4b76c70;
uintptr_t hashesCounted = base + 0x4b778cc;
uintptr_t clickWatched = base + 0x637cff4;
uintptr_t pressWatched = base + 0x637d080;
uintptr_t mouseWatched = base + 0x6398030;
uintptr_t dragWatched = base + 0x63980bc;
uintptr_t sourceRead = base + 0x4b767ac;
uintptr_t scriptKeyMade = base + 0x42e1e84;
uintptr_t readData = base + 0x4b8d960;
uintptr_t serverMade = base + 0x65d31f4;
uintptr_t serverFilled = base + 0x65d32dc;
uintptr_t serverGreeted = base + 0x659252c;
uintptr_t commandEchoed = base + 0x2277884;
uintptr_t scriptEchoed = base + 0x2268bc8;
uintptr_t studioPrint = base + 0x2f969c8;
uintptr_t versionRefused = base + 0x7dde448;
uintptr_t optionsCopied = base + 0x288cc8c;
uintptr_t stringStorage = base + 0x6adf898;
uintptr_t assetStorage = base + 0x6adfb60;
uintptr_t indexStorage = base + 0x6adfdc4;
uintptr_t channelMade = base + 0x1e92438;
uintptr_t placeWritten = base + 0x7141834;
uintptr_t chunkWritten = base + 0x4b94a84;
uintptr_t watchStarted = base + 0x857c7d8;
uintptr_t launchFinished = base + 0x857cbe4;
uintptr_t pathRead = base + 0x1e74348;
uintptr_t framesReset = base + 0x30b675c;
uintptr_t trianglesRegistered = base + 0xc1c680;
uintptr_t drawsRegistered = base + 0xc1c744;
uintptr_t monitorAdded = base + 0x2980ba4;
uintptr_t monitorAsked = base + 0x2983a8c;
alignas(8) char ourCommand[] = "--[[Renium]]";

// The command bar evaluates through the debugger's server, which keeps what a command
// returned so that a person can open its tables, in Edit for as long as the place is open.
// Our program has its answer already. Give Studio a list that goes with the command.
struct Results {
    int next = 1;
    void *buckets = nullptr;
    size_t count = 0;
    void *first = nullptr;
    size_t size = 0;
    float load = 1;
};
struct Evaluated {
    Evaluated(Evaluated &&); // never defined, as the answer is made in place
    ~Evaluated() {}
    char text[256];
};
extern "C" void listResult(void *value, void *context, Results *list, Evaluated *answer, const char *run) {
    auto evaluate = (Evaluated (*)(void *, void *, Results *))(base + 0x47722b4);
    // The request begins with the command's text.
    bool ours = !(*(const std::string **)(run + at(0x477cc7c, 8)))->compare(0, sizeof ourCommand - 1, ourCommand);
    Results mine;
    new (answer) Evaluated(evaluate(value, context, ours ? &mine : list));
    if (!ours) return;
    ((void (*)(void *))(base + 0x4780cdc))(&mine.buckets);
    if (mine.buckets) ((void (*)(void *))(base + 0x42d769c))(mine.buckets);
    *(int *)((char *)answer + at(0x4772374, 0xd8)) = 0; // how many results
}
}
#define FROM(name, target) "adrp x16, _" #name "@PAGE\n" \
    "ldr x16, [x16, _" #name "@PAGEOFF]\n" \
    "cmp x30, x16\nb.eq " #target "f\n"
#define KEPT "stp x29, x30, [sp, #-96]!\nmov x29, sp\nstp x0, x1, [sp, #16]\nstp x2, x3, [sp, #32]\n" \
    "stp x4, x5, [sp, #48]\nstp x6, x7, [sp, #64]\nstr x8, [sp, #80]\n"
#define GIVEN "ldp x0, x1, [sp, #16]\nldp x2, x3, [sp, #32]\nldp x4, x5, [sp, #48]\nldp x6, x7, [sp, #64]\n" \
    "ldr x8, [sp, #80]\nldp x29, x30, [sp], #96\nret\n"
__attribute__((naked)) static void studioCall() {
    // A saved place comes here for each of its characters, and an object with every change.
    __asm__(FROM(textPut, 71)
            FROM(changeTold, 205)
            FROM(settingSought, 115)
            FROM(nodeLaidOut, 206)
            FROM(measuringLabel, 432)
            FROM(measuringButton, 432)
            FROM(measuringBox, 433)
            FROM(labelMeasured, 419)
            FROM(buttonMeasured, 419)
            FROM(boxMeasured, 419)
            FROM(reniumViewCaller, 1)
            FROM(buttonLoaded, 3)
            FROM(labelLoaded, 4)
            FROM(captureAsync, 5)
            FROM(captureScreenshot, 5)
            FROM(captureRequest, 5)
            FROM(breakpointEnded, 6)
            FROM(displayEnded, 7)
            FROM(cloneEnded, 8)
            FROM(debuggerSide, 9)
            FROM(serverSide, 9)
            FROM(childAdded, 101)
            FROM(childRemoved, 10)
            FROM(indicatorLinked, 11)
            FROM(propertyChanged, 12)
            FROM(recoveryCompared, 82)
            FROM(modeChecked, 438)
            FROM(comparisonMade, 119)
            FROM(localSaved, 118)
            FROM(saveWritten, 128)
            FROM(testAsked, 129)
            FROM(testAlone, 136)
            FROM(testMade, 137)
            FROM(modeChanged, 141)
            FROM(modeReceived, 141)
            FROM(characterLeft, 141)
            FROM(characterCame, 141)
            FROM(characterLeftAnew, 142)
            FROM(characterCameAnew, 142)
            FROM(modeChangedAnew, 143)
            FROM(serverSaved, 130)
            FROM(workerSaved, 118)
            FROM(copySaved, 118)
            FROM(objectAdded, 42)
            FROM(objectRemoving, 42)
            FROM(parentSet, 43)
            FROM(parentChecked, 149)
            FROM(parentGiven, 150)
            FROM(parentGivenNow, 150)
            FROM(parentAssigned, 150)
            FROM(parentTaken, 150)
            FROM(parentLoaded, 150)
            FROM(leavesTold, 212)
            FROM(childLeaves, 212)
            FROM(comesTold, 213)
            FROM(listenersAsked, 214)
            FROM(childPlaced, 215)
            FROM(childPlaced1, 216)
            FROM(childPlaced2, 217)
            FROM(childPlaced3, 218)
            FROM(eventHeard, 157)
            FROM(argumentsHeard, 157)
            FROM(eventAwaited, 210)
            FROM(waitPutOff, 211)
            FROM(changedInParallel, 158)
            FROM(planCancelled, 159)
            FROM(planEnded, 542)
            FROM(blockCast, 200)
            FROM(blockCastEnded, 543)
            FROM(groundSearched, 201)
            FROM(cellsCounted, 202)
            FROM(partsFell, 410)
            FROM(summariesTold, 411)
            FROM(sweepStarted, 412)
            FROM(placeGiven, 413)
            FROM(labelRenewed, 414)
            FROM(materialRenewed, 414)
            FROM(markersRead, 203)
            FROM(wayAsked, 204)
            FROM(wayAskedAnew, 204)
            FROM(nodePlaced, 207)
            FROM(pageCame, 208)
            FROM(pageWent, 209)
            FROM(dragMoves, 219)
            FROM(frameDragMoves, 222)
            FROM(dragEnds, 343)
            FROM(dragMoved, 343)
            FROM(dragTurns, 343)
            FROM(dragTurnMoves, 343)
            FROM(dragTurned, 343)
            FROM(selectorsNot, 344)
            FROM(selectorsNear, 344)
            FROM(selectorsHas, 344)
            FROM(inputSelects, 345)
            FROM(inputSelectsOn, 345)
            FROM(inputSelectsAgain, 345)
            FROM(stickSelects, 345)
            FROM(scriptSelects, 346)
            FROM(keySelects, 347)
            FROM(goneSelectsFirst, 347)
            FROM(goneSelects, 348)
            FROM(placeShowsModal, 252)
            FROM(otherShowsModal, 252)
            FROM(looksEnd, 253)
            FROM(humanoidCame, 254)
            FROM(humanoidNamed, 255)
            FROM(worldAsked, 256)
            FROM(humanoidTaken, 257)
            FROM(movedByJoints, 258)
            FROM(animatorsMove, 259)
            FROM(animatorsMoveFirst, 259)
            FROM(animatorsMoveLast, 259)
            FROM(pageFound, 349)
            FROM(tabOpened, 227)
            FROM(tabOpenedAtOnce, 227)
            FROM(tabOpenedAtLine, 227)
            FROM(scriptSought, 232)
            FROM(documentSought, 232)
            FROM(uploadsLeft, 228)
            FROM(uploadsLeftAtOnce, 228)
            FROM(uploadsLeftLater, 228)
            FROM(uploadsEnded, 229)
            FROM(uploadsForgotten, 230)
            FROM(partPosed, 234)
            FROM(bonePosed, 234)
            FROM(meshShaped, 235)
            FROM(firstPartFound, 236)
            FROM(secondPartFound, 236)
            FROM(frameDragged, 239)
            FROM(frameSet, 239)
            FROM(frameTurned, 239)
            FROM(referenceAsked, 240)
            FROM(jobNamed, 242)
            FROM(jobEnds, 243)
            FROM(operandOpened, 245)
            FROM(operandRead, 246)
            FROM(joinTimed, 247)
            FROM(terrainChanged, 13)
            FROM(ribbonRegistered, 14)
            FROM(buttonEnabled, 15)
            FROM(buttonFlags, 15)
            FROM(buttonLabel, 15)
            FROM(actionAdded, 105)
            FROM(actionEnabled, 105)
            FROM(actionShown, 105)
            FROM(actionChecked, 105)
            FROM(actionShortcut, 105)
            FROM(actionRenamed, 105)
            FROM(chatArguments, 16)
            FROM(firstMovedPart, 18)
            FROM(heartbeat, 20)
            FROM(physicsStepped, 260)
            FROM(viewStepped, 40)
            FROM(playerProfiled, 135)
            FROM(terrainQueued, 192)
            FROM(terrainResumed, 192)
            FROM(terrainMeasured, 193)
            FROM(terrainBuilt, 132)
            FROM(pictureAnswered, 221)
            FROM(filesSought, 417)
            FROM(debuggerStops, 418)
            FROM(debuggerGoesOn, 418)
            FROM(debuggerStopped, 418)
            FROM(debuggerConnected, 418)
            FROM(debuggerAnswers, 418)
            FROM(packSucceeded, 434)
            FROM(packFailed, 435)
            FROM(propsSucceeded, 436)
            FROM(propsFailed, 437)
            FROM(pictureRetried, 220)
            FROM(terrainPrepared, 140)
            FROM(documentMade, 144)
            FROM(tasksFlushed, 544)
            FROM(tasksOfPlace, 544)
            FROM(tasksOfNone, 544)
            FROM(airAsked, 145)
            FROM(airAskedLater, 145)
            FROM(flagsCounted, 190)
            FROM(resultHere, 194)
            FROM(resultSent, 194)
            FROM(docksRestored, 195)
            FROM(breakpointMet, 196)
            FROM(stepMade, 196)
            FROM(breakpointPassed, 196)
            FROM(errorMet, 197)
            FROM(errorCaught, 197)
            FROM(scriptStands, 198)
            FROM(scriptGoesOn, 199)
            FROM(trianglesRegistered, 156)
            FROM(drawsRegistered, 156)
            FROM(terrainListed, 139)
            FROM(rightsAsked, 41)
            FROM(scriptsWatched, 146)
            FROM(scriptStopped, 147)
            FROM(testStopped, 148)
            FROM(updatingLayer, 155)
            FROM(atPoint, 154)
            FROM(inCircle, 154)
            FROM(textQueued, 422)
            FROM(dataReceived, 423)
            FROM(dataSent, 423)
            FROM(physicsReceived, 423)
            FROM(physicsSent, 423)
            FROM(physicsReceivedOther, 424)
            FROM(physicsSentOther, 424)
            FROM(labelLayout, 21)
            FROM(letterPressed, 420)
            FROM(letterMoved, 420)
            FROM(letterMovedNext, 420)
            FROM(letterMovedLast, 420)
            FROM(letterTouched, 420)
            FROM(linePressed, 421)
            FROM(lineMoved, 421)
            FROM(lineMovedNext, 421)
            FROM(lineMovedLast, 421)
            FROM(lineTouched, 421)
            FROM(lineAsked, 421)
            FROM(boundsRequest, 85)
            FROM(boundsLoaded, 86)
            FROM(modulesCleared, 23)
            FROM(textResized, 24)
            FROM(gridRegistered, 25)
            FROM(lastList, 80)
            FROM(stackReturned, 31)
            FROM(flagCounted, 33)
            FROM(threadSleeps, 35)
            FROM(stackMapped, 36)
            FROM(versionAsked, 34)
            FROM(resultListed, 37)
            FROM(bodyMade, 45)
            FROM(answerAwaited, 61)
            FROM(answerAwaitedThere, 61)
            FROM(camerasListed, 63)
            FROM(camerasListedLater, 62)
            FROM(sourceMade, 88)
            FROM(settingsURLMade, 89)
            FROM(contextMade, 45)
            FROM(propertyMade, 45)
            FROM(propertyCounted, 45)
            FROM(propertyListed, 45)
            FROM(messageSent, 64)
            FROM(scriptsStepped, 66)
            FROM(sessionChanged, 46)
            FROM(messageKept, 56)
            FROM(linePrinted, 75)
            FROM(valuesPrinted, 76)
            FROM(addressNoted, 57)
            FROM(drawingNoted, 58)
            FROM(stepNoted, 59)
            FROM(inputMade, 96)
            FROM(stepListed, 60)
            FROM(motionKept, 45)
            FROM(requestAllocates, 83)
            FROM(connectionAllocates, 83)
            FROM(requestTaken, 185)
            FROM(requestTakenLater, 185)
            FROM(requestLeft, 186)
            FROM(requestAdded, 187)
            FROM(creatorRead, 251)
            FROM(chatRead, 251)
            FROM(linkedAsked, 248)
            FROM(linkedGiven, 249)
            FROM(linkedGivenLater, 249)
            FROM(linkedInFile, 250)
            FROM(linkedInText, 250)
            FROM(linkedInCopy, 250)
            FROM(linkedInServer, 250)
            FROM(linkedInClient, 250)
            FROM(linkedInBoth, 250)
            FROM(placesAsked, 188)
            FROM(urgentPlacesAsked, 189)
            FROM(fontAllocates, 47)
            FROM(resultKept, 48)
            FROM(textCached, 49)
            FROM(textStored, 49)
            FROM(actionNamed, 49)
            FROM(actionCopied, 103)
            FROM(eventWritten, 50)
            FROM(keyAppended, 87)
            FROM(fieldsCopied, 51)
            FROM(furtherCopied, 51)
            FROM(countsCopied, 52)
            FROM(counterMade, 94)
            FROM(counterHeld, 94)
            FROM(pointMade, 94)
            FROM(counterNamed, 95)
            FROM(pointNamed, 95)
            FROM(statNamed, 95)
            FROM(shapesWalked, 68)
            FROM(itemsInserted, 27)
            FROM(jsonClosed, 28)
            FROM(storageOpened, 425)
            FROM(storageWritten, 426)
            FROM(storageFailed, 426)
            FROM(taskRun, 70)
            FROM(scriptCompiled, 77)
            FROM(scriptLoaded, 65)
            FROM(moduleLoaded, 131)
            FROM(treeAsked, 72)
            FROM(treeWritten, 73)
            FROM(childrenMade, 74)
            FROM(serverMade, 30)
            FROM(serverFilled, 30)
            FROM(serverGreeted, 30)
            FROM(chunkHeader, 32)
            FROM(headRead, 341)
            FROM(objectsRead, 342)
            FROM(objectsChecked, 241)
            FROM(patchRead, 339)
            FROM(toolRead, 329)
            FROM(childTold, 336)
            FROM(descendantTold, 336)
            FROM(modelCounted, 337)
            FROM(hashesCounted, 337)
            FROM(clickWatched, 338)
            FROM(pressWatched, 338)
            FROM(mouseWatched, 338)
            FROM(dragWatched, 338)
            FROM(settingsRead, 340)
            FROM(updatingDetails, 427)
            FROM(leavingLoop, 428)
            FROM(loopEnded, 429)
            FROM(settingsFetched, 324)
            FROM(historyOpened, 330)
            FROM(historyStarted, 330)
            FROM(historyResumed, 330)
            FROM(historySwitched, 334)
            FROM(partsNotedAtWaypoint, 335)
            FROM(partsNotedAsNamed, 335)
            FROM(partsNotedAtRun, 335)
            FROM(recordingBegun, 331)
            FROM(recordingCancelled, 332)
            FROM(recordingCommitted, 332)
            FROM(recordingAppended, 332)
            FROM(stepUndone, 238)
            FROM(stepRedone, 238)
            FROM(historyForgotten, 237)
            FROM(changeWalked, 333)
            FROM(redoWalked, 333)
            FROM(undoWalked, 333)
            FROM(sourceRead, 84)
            FROM(scriptKeyMade, 191)
            FROM(commandEchoed, 38)
            FROM(scriptEchoed, 38)
            FROM(versionRefused, 79)
            FROM(optionsCopied, 90)
            FROM(stringStorage, 120)
            FROM(assetStorage, 120)
            FROM(indexStorage, 120)
            FROM(channelMade, 93)
            FROM(placeWritten, 91)
            FROM(chunkWritten, 92)
            FROM(watchStarted, 97)
            FROM(sampleFilled, 116)
            FROM(pointsMade, 171)
            FROM(pointsDropped, 173)
            FROM(pointsDeleted, 173)
            FROM(moduleFinished, 172)
            FROM(sampleDropped, 117)
            FROM(entrySought, 182)
            FROM(keySought, 179)
            FROM(sourceSought, 180)
            FROM(contextSought, 177)
            FROM(entriesAsked, 176)
            FROM(entriesTaken, 177)
            FROM(entriesWritten, 178)
            FROM(entriesMerged, 176)
            FROM(textAsked, 431)
            FROM(tablesSwapped, 183)
            FROM(tableEmptied, 181)
            FROM(tableFilled, 174)
            FROM(tableChanged, 175)
            FROM(sumsMade, 184)
            FROM(sumsMadeThere, 184)
            FROM(launchFinished, 98)
            FROM(pathRead, 99)
            FROM(framesReset, 100)
            FROM(textsRead, 107)
            FROM(memberMarked, 108)
            FROM(deprecatedShown, 109)
            FROM(descriptionsAsked, 110)
            FROM(docsLoaded, 113)
            FROM(settingChanged, 114)
            FROM(monitorAdded, 126)
            FROM(monitorAsked, 127)
            "adrp x16, _touchFirst@PAGE\nldr x16, [x16, _touchFirst@PAGEOFF]\ncmp x30, x16\n"
            "adrp x16, _touchLast@PAGE\nldr x16, [x16, _touchLast@PAGEOFF]\n"
            "ccmp x30, x16, #2, hs\nb.ls 44f\n"
            "b __ZNK7QWidget7actionsEv\n"
            "1: b _reniumMakeView\n"
            "3: mov x30, x9\n"
            FROM(textureRequest, 29)
            FROM(imageRequested, 112)
            FROM(fileCounted, 415)
            FROM(fileAsked, 416)
            FROM(fontFile, 22)
            FROM(typesetterClosed, 26)
            FROM(shapeConverted, 67)
            FROM(scriptsRead, 104)
            FROM(worldListed, 133)
            FROM(spawnLeft, 134)
            FROM(partTried, 138)
            FROM(partReached, 224)
            FROM(unionKeyed, 231)
            FROM(rowCut, 233)
            FROM(jointsLeft, 225)
            FROM(jointCleared, 225)
            FROM(jointPartLeft, 225)
            FROM(jointsEntered, 226)
            FROM(jointPartEntered, 226)
            "mov w1, #0\nb _reniumImageLoaded\n"
            "4: mov x30, x9\nmov w1, #1\nb _reniumImageLoaded\n"
            "5: b _reniumCapture\n"
            "6: b _removeBreakpoint\n"
            "7: b _removeShown\n"
            "8: b _removeClone\n"
            "9: b _openSide\n"
            "101: b _parentProxy\n"
            "10: b _removed\n"
            "11: mov x1, x19\nb _indicator\n"
            "12: mov x1, x19\nmov x2, x20\nb _askSaved\n"
            "42: mov x1, x19\nmov x2, #0\nb _askSaved\n"
            "43: mov x2, x22\nb _objectMoved\n"
            "149: b _checkParent\n"
            "150: b _setParent\n"
            "212: b _tellLeaves\n"
            "213: b _tellComes\n"
            "214: b _leavesHeard\n"
            "215: mov w1, #0\nb _sortLayout\n"
            "216: mov w1, #1\nb _sortLayout\n"
            "217: mov w1, #2\nb _sortLayout\n"
            "218: mov w1, #3\nb _sortLayout\n"
            "157: b _hearsLater\n"
            "210: b _goesOnLater\n"
            "211: b _putOff\n"
            // Studio's own function ends here instead, as this call was to end Studio.
            "158: mov x0, x21\nmov x1, x20\nmov x2, x19\nldp x29, x30, [sp, #0x20]\n"
            "ldp x20, x19, [sp, #0x10]\nldp x22, x21, [sp], #0x30\nb _tellLater\n"
            "159: b _cancelPlan\n"
            "542: mov x30, x9\nldp x20, x19, [sp], #0x20\nb _cancelPlan\n"
            "200: mov x6, x8\nb _castBlock\n"
            "543: mov x30, x9\nadd sp, sp, #0x90\nmov x6, x8\nb _castInWorld\n"
            "201: b _groundIn\n"
            "202: b _cellsOf\n"
            "203: b _markerNames\n"
            "204: b _askWay\n"
            "205: b _tellChange\n"
            "206: mov x30, x9\nb _layOut\n"
            "207: mov x30, x9\nb _placeNode\n"
            "208: mov x2, #0\nb _turnPage\n"
            "209: mov x2, #1\nb _turnPage\n"
            // What moves a dragged object. It is gone if the script's own function for the drag has ended
            // that. Studio's function goes to its end then and says no, as where nobody drags.
            "219: cbnz x0, 430f\n"
            "adrp x16, _dragOver@PAGE\nldr x16, [x16, _dragOver@PAGEOFF]\nbr x16\n"
            "430: ldr x8, [x0]\n"
            "223: ret\n"
            "222: ldr x0, [x19, #0x1d8]\ncbnz x0, 223b\n"
            "add x0, sp, #0x30\nadrp x16, _timingOver@PAGE\nldr x16, [x16, _timingOver@PAGEOFF]\nblr x16\nmov w0, #0\n"
            "adrp x16, _frameDragOver@PAGE\nldr x16, [x16, _frameDragOver@PAGEOFF]\nbr x16\n"
            "343: ldr x0, [x19, #0x1d8]\ncbnz x0, 223b\nadrp x0, _nobody@PAGE\nadd x0, x0, _nobody@PAGEOFF\nret\n"
            "344: b _readSelectors\n"
            "345: mov x4, x8\nb _selectNext\n"
            "346: b _selectIn\n"
            "347: b _selectFirst\n"
            "348: b _selectNear\n"
            "252: b _modalShows\n"
            "253: b _looksDone\n"
            "254: b _humanoidComes\n"
            "255: b _humanoidListed\n"
            "256: b _worldSettings\n"
            "257: b _worldTakes\n"
            "258: mov x30, x9\nb _moveByJoints\n"
            "259: b _animatorsStep\n"
            // The page with the selected object is found and jumped to. Scripts hear of the jump and may
            // change the pages, so Studio's walk through the list it holds ends with this page.
            "349: add x23, x24, #-1\nadrp x16, _pageJumps@PAGE\nldr x16, [x16, _pageJumps@PAGEOFF]\nbr x16\n"
            "13: mov x30, x9\nb _terrainEdited\n"
            "14: b _registerModel\n"
            "15: b _buttonState\n"
            "105: b _actionState\n"
            // Studio already checks for equal iterators and a null first part.
            "16: cbz x0, 17f\nldp x8, x9, [x0]\nret\n"
            "17: mov x8, #0\nmov x9, #0\nret\n"
            "18: cbz x8, 19f\nldr x0, [x8]\nret\n"
            "19: mov x0, #0\nret\n"
            "20: mov x1, x20\nb _reniumHeartbeat\n"
            "260: b _recordedPhysics\n"
            "40: b _reniumPreRender\n"
            "41: b _ownRights\n"
            "155: mov x30, x9\nb _updateHits\n"
            "154: b _hitLayer\n"
            "419: mov x1, x19\nb _textSize\n" // x19 holds the object with the text
            "420: b _findLetter\n"
            "421: b _seekLetter\n"
            "432: mov w5, #0\nmov x4, x30\nmov x30, x9\nb _measureControl\n"
            "433: mov w5, #1\nmov x4, x30\nmov x30, x9\nb _measureControl\n"
            "422: b _queueText\n"
            "423: b _networkRate\n"
            "424: b _physicsRate\n"
            "434: mov w6, #0\nb _packReply\n"
            "435: mov w6, #1\nb _packReply\n"
            "436: mov w6, #2\nb _packReply\n"
            "437: mov w6, #3\nb _packReply\n"
            "21: b _markLayer\n"
            "85: b _textBounds\n"
            "86: mov x30, x9\nldr x0, [x2], #16\nb _textBounds\n"
            "22: b _reniumReadFont\n"
            "29: b _queueTexture\n"
            "112: b _imageRequest\n"
            "116: b _sampleReady\n"
            "171: b _hullPoints\n"
            "173: b _dropPoints\n"
            "117: b _dropSample\n"
            "23: b _clearModules\n"
            "24: mov x2, x8\nb _resizeText\n"
            "25: mov x2, x8\nb _gridTask\n"
            "31: mov x1, x21\nmov x2, x20\nb _recycleStack\n"
            "33: b _countFlag\n"
            "35: b _sleepThread\n"
            "36: b _mapStack\n"
            "34: b _versionText\n"
            // x20 leads to the request.
            "37: mov x3, x8\nmov x4, x20\nb _listResult\n"
            "44: b _touchTime\n"
            "45: b _makeBody\n"
            "330: b _emptyHistory\n"
            "331: b _beginRecording\n"
            "332: b _endRecording\n"
            "333: b _walkRecords\n"
            "334: b _historyOff\n"
            "335: b _noteParts\n"
            // x8 points to the last list. Only on exhaustion return through the epilogue.
            "80: cbnz x0, 81f\nmov x0, x8\nadd x30, x30, #44\nb _takeSlot\n"
            "81: ret\n"
            "61: mov x4, x19\nb _waitAnswer\n"
            "63: mov x8, x19\nb _listCameras\n"
            "62: b _listCameras\n"
            "88: b _makeSource\n"
            "89: b _settingsURL\n"
            "90: b _playerOptions\n"
            "120: b _joinStorage\n"
            "104: mov x2, x21\nb _cachedScripts\n"
            "93: b _pluginChannel\n"
            "91: b _writePlace\n"
            "92: b _compressChunk\n"
            "97: b _watchChild\n"
            "98: mov x1, x23\nb _finishLaunch\n"
            "99: b _serverPath\n"
            "100: b _resetFrames\n"
            "107: b _readTexts\n"
            "174: b _keepTable\n"
            "175: b _tellOfTable\n"
            "184: b _makeSums\n"
            // Studio's own instruction, then a look with all that the function was given left as it is.
            "176: mov x20, x0\n" KEPT "mov w2, #0\nbl _openTable\n" GIVEN
            "177: mov x19, x0\n" KEPT "mov w2, #0\nbl _openTable\n" GIVEN
            "178: mov x28, x0\n" KEPT "mov w2, #0\nbl _openTable\n" GIVEN
            "179: mov x21, x0\n" KEPT "mov w2, #0\nbl _openTable\n" GIVEN
            "180: mov x20, x2\n" KEPT "mov w2, #0\nbl _openTable\n" GIVEN
            "181: mov x20, x1\n" KEPT "mov w2, #0\nbl _openTable\n" GIVEN
            "182: mov x20, x1\n" KEPT "mov w2, #1\nbl _openTable\n" GIVEN
            "183: mov x20, x0\n" KEPT "mov w2, #2\nbl _openTable\n" GIVEN
            "431: add x29, sp, #0x50\n" KEPT "mov w2, #0\nbl _openTable\n" GIVEN
            "108: add x30, x30, #0x8c\nret\n"  // past the mark
            // x20 is the setting. Nothing is in x21 yet.
            "109: mov w2, w20\nmov x21, x30\nbl _showDeprecated\n"
            "add x8, x21, #0x44\ncmp w0, #0\ncsel x21, x21, x8, ne\nret x21\n"
            "110: mov x30, x9\nmov x0, x8\nb _giveDescriptions\n"
            "113: b _loadDocs\n"
            "114: mov x30, x9\nmov x6, x9\nb _changeSetting\n"
            // Back to the search, for whom it was.
            "115: stp x0, x1, [sp, #-32]!\nstp x9, x30, [sp, #16]\nmov x2, x9\nbl _findSetting\n"
            "ldp x30, x16, [sp, #16]\nldp x0, x1, [sp], #32\nstp x26, x25, [sp, #-0x50]!\nbr x16\n"
            "126: b _addMonitor\n"
            "127: b _awaitStep\n"
            "64: b _sendLasting\n"
            "66: b _stepScripts\n"
            "192: b _terrainQueue\n"
            "193: b _terrainLength\n"
            "132: b _buildTerrain\n"
            "221: b _pictureAnswer\n"
            "220: b _retryPicture\n"
            // x19 is the world. One that has left goes on at the function's end. The next instruction sets x20.
            "133: mov x1, x19\nmov x20, x30\nbl _worldStays\n"
            "adrp x16, _worldLeft@PAGE\nldr x16, [x16, _worldLeft@PAGEOFF]\ncmp x0, #0\ncsel x16, x20, x16, ne\nbr x16\n"
            "134: b _leaveSpawner\n"
            "144: b _nextDocument\n"
            "135: b _profiledPlayer\n"
            "145: b _airWorkedOut\n"
            "190: mov x30, x9\nmov w1, #4\nb _countFlags\n"
            "194: b _giveResult\n"
            "195: b _restoreDocks\n"
            "196: b _pauseAt\n"
            "197: b _pauseOn\n"
            "198: b _standsStill\n"
            "199: mov x4, x19\nb _standsNoMore\n"
            "156: b _registerSceneCount\n"
            "146: b _scriptBegan\n"
            "147: mov x30, x9\nldp x20, x19, [sp], #0x20\nb _endScript\n"
            "148: b _stopTest\n"
            "140: b _prepareTerrain\n"
            "139: b _listTerrain\n"
            "227: b _openTab\n"
            "232: b _scriptInPlace\n"
            "233: b _cutRow\n"
            "234: b _poseOf\n"
            "235: b _shapeWorkedOut\n"
            "236: b _partWith\n"
            "239: mov x1, x8\nmov x2, x19\nb _moveDragged\n"
            "240: b _referenceTurn\n"
            "242: mov x2, x19\nb _jobMade\n"
            "243: mov x3, x19\nb _jobDone\n"
            "245: ret\n"
            "246: mov x1, x8\nmov x2, x22\nb _operandTaken\n"
            "247: mov x1, x19\nb _solidJoined\n"
            "237: mov x30, x9\nb _forgetHistory\n"
            "238: b _playRecords\n"
            "228: b _uploadToFile\n"
            "229: b _endUploads\n"
            "230: b _forgetUploads\n"
            // x19 is the empty map of keys and x20 the union. x21 is done with there.
            "231: mov x0, x19\nmov x1, x20\nmov x21, x30\nbl _keyUnion\nmov w8, #0x3f800000\nret x21\n"
            "225: b _jointLeaves\n"
            // x0 is the world and x19 the joint. Studio's own branch there only returns, see RETURNS.
            "226: mov x1, x19\nb _jointEnters\n"
            "410: b _partsFall\n"
            "411: b _touchesTold\n"
            // x19 is the job. Without positions it goes on where one that failed is over.
            "412: mov x1, x19\nbl _sweepBegins\nbr x0\n"
            "413: b _placeShown\n"
            "414: b _askedAgain\n"
            "415: b _countFile\n"
            "416: b _askFile\n"
            "417: b _filesThere\n"
            "418: b _debuggerTold\n"
            // x19 is what has been reached. The next instructions read it from x1, and w24 is the next part.
            "224: mov x0, x19\nmov x24, x30\nbl _nextPart\nmov x1, x19\n"
            "adrp x16, _partsOver@PAGE\nldr x16, [x16, _partsOver@PAGEOFF]\ncmp w0, #0\ncsel x16, x16, x24, lt\nmov w24, w0\nbr x16\n"
            // How far a part has to be inside is in s8. x24 gets the answer next.
            "138: fmov s0, s8\nmov x24, x30\nbl _pairTried\n"
            "adrp x16, _partTouches@PAGE\nldr x16, [x16, _partTouches@PAGEOFF]\ncmp x0, #1\ncsel x16, x16, x24, eq\nbr x16\n"
            "46: b _noteSession\n"
            "83: b _networkMemory\n"
            "185: b _finishedRequest\n"
            "186: b _cancelRequest\n"
            "187: b _addRequest\n"
            "251: b _readKind\n"
            "248: b _mayLoad\n"
            "249: b _giveSource\n"
            "250: b _awaitLinked\n"
            "188: b _requestPlaces\n"
            "189: b _urgentPlaces\n"
            "47: b _fontMemory\n"
            "48: b _keepResult\n"
            "49: b _copyText\n"
            "103: b _actionText\n"
            "50: b _writeText\n"
            "87: b _keepKey\n"
            "51: b _copyFields\n"
            "52: b _copyCounts\n"
            "94: b _newCount\n"
            "95: b _copyCountName\n"
            "56: b _keepMessage\n"
            // x20 holds the message, x21 the listener.
            "75: mov x1, x20\nmov x2, x21\nmov w3, #0\nb _hearLine\n"
            "76: mov x1, x20\nmov x2, x21\nmov w3, #1\nb _hearLine\n"
            "57: b _noteAddress\n"
            "58: b _noteDrawing\n"
            "59: b _noteStep\n"
            "96: b _firstInput\n"
            "60: b _listStep\n"
            "67: b _convertShape\n"
            "68: b _convertShapes\n"
            "26: mov x1, x19\nb _closeTextBuffers\n"
            // x20 holds the list. The next instruction restores x20 and x19.
            "27: mov x0, x20\nmov x20, x30\nbl _dropItemList\n"
            "ldp x29, x30, [sp, #64]\nret x20\n"
            "28: mov x1, x8\nb _closeJsonWriter\n"
            "425: b _storageJson\n"
            "426: b _closeStorageJson\n"
            "427: mov x30, x9\nb _refreshDetails\n"
            "428: b _aboutToQuit\n"
            "429: b _saveFinalSettings\n"
            "70: mov x1, x8\nb _runTask\n"
            "71: mov x30, x9\nb _putText\n"
            "72: b _askTree\n"
            "73: b _writeTree\n"
            "74: b _makeChildren\n"
            "77: b _compileScript\n"
            "65: b _loadBytecode\n"
            "131: b _loadModule\n"
            "172: b _finishModule\n"
            "339: b _readPatch\n"
            "329: b _readTool\n"
            "336: b _tellOfChild\n"
            "337: b _countModel\n"
            "338: b _watchesGui\n"
            "340: b _readSettings\n"
            "341: b _readHead\n"
            "342: b _readObjects\n"
            "241: b _checkObjects\n"
            "324: b _fetchedSettings\n"
            "82: b _alreadyRecovered\n"
            "438: b _recoveryMode\n"
            "119: b _comparePlace\n"
            "118: b _saveLocal\n"
            "128: b _writeSave\n"
            "129: b _askTest\n"
            "130: b _saveServer\n"
            "136: b _childrenGone\n"
            "137: b _hearServer\n"
            "141: b _noteModel\n"
            "142: b _noteModelAnew\n"
            "143: mov x30, x9\nldr x0, [x0, #40]\nb _noteModelAnew\n"
            "84: mov x3, x21\nb _readSource\n"  // the string being filled
            "191: b _scriptKey\n"
            "544: b _placeTasks\n"
            // x19 is the request.
            "79: mov x1, x19\nb _refuseVersion\n"
            "30: mov w0, #3\nret\n"  // the DataModel before any place
            // x24 and x25 are the bytes Studio may use in place. It has not used
            // x26 to x28 yet.
            "32: mov x26, x30\nmov x27, x0\nmov x28, x1\nbl _nextChunk\n"
            "mov x0, x27\nmov x1, x28\nmov w2, #16\nmov x8, x19\n"
            "adrp x16, _readData@PAGE\nldr x16, [x16, _readData@PAGEOFF]\nblr x16\n"
            "mov x0, x27\nmov x1, x28\nmov x2, x25\nbl _markedChunk\ncmp x1, #0\n"
            "csel x24, x0, x24, ne\ncsel x25, x1, x25, ne\nret x26\n"
            // The game would read our source in its log. Print other commands.
            "38: adrp x9, _ourCommand@PAGE\nldr x9, [x9, _ourCommand@PAGEOFF]\n"
            "ldr x10, [sp]\nldr x10, [x10]\ncmp x9, x10\nb.eq 39f\n"
            "adrp x16, _studioPrint@PAGE\nldr x16, [x16, _studioPrint@PAGEOFF]\nbr x16\n"
            "39: ret");
}
extern Widgets actions(QObject *) __asm__("__ZNK7QWidget7actionsEv");
__attribute__((used, section("__DATA,__interpose")))
static const struct { void *use, *orig; } viewAdapter = {(void *)studioCall, (void *)actions};

// The simulator draws the phone case and on-screen keyboard around the
// viewport in Qt. Neither appears in a capture of Studio's Metal layer.
template<size_t N> static bool startsWith(const Array &path, const char16_t (&prefix)[N]) {
    return path.d->size >= int(N - 1) && !memcmp(path.bytes(), prefix, (N - 1) * sizeof(char16_t));
}
extern bool loadImage(void *, const Array &, const char *) __asm__("__ZN6QImage4loadERK7QStringPKc");
static bool contentImage(void *image, const Array &path, const char *format) {
    if (startsWith(path, u":/images/DeviceWireframes/") || startsWith(path, u":/images/KeyboardWireframes/"))
        return false;
    return loadImage(image, path, format);
}
__attribute__((used, section("__DATA,__interpose")))
static const struct { decltype(&loadImage) use, orig; } art = {contentImage, loadImage};

// Plugins bring icons of up to 500 pixels a side for their buttons, and Qt keeps each in full, 1 MB.
// No picture of headless has a toolbar in it, so they are kept in the size of a button.
struct Picture { void *fields[4]; };
extern Picture pixmapOf(const Picture &, int) __asm__("__ZN7QPixmap9fromImageERK6QImage6QFlagsIN2Qt19ImageConversionFlagEE");
extern Picture scaled(const Picture &, const int (&size)[2], int aspect, int mode)
    __asm__("__ZNK6QImage6scaledERK5QSizeN2Qt15AspectRatioModeENS3_18TransformationModeE");
extern int widthOf(const Picture &) __asm__("__ZNK6QImage5widthEv");
extern int heightOf(const Picture &) __asm__("__ZNK6QImage6heightEv");
extern void dropImage(Picture *) __asm__("__ZN6QImageD1Ev");
static Picture buttonIcon(const Picture &image, int flags) {
    const int most[]{64, 64};
    if (lacks("buttonIcon") || (uintptr_t)__builtin_return_address(0) != base + 0x855b95c ||
        (widthOf(image) <= most[0] && heightOf(image) <= most[1])) return pixmapOf(image, flags);
    auto icon = scaled(image, most, 1, 1);  // in proportion, smoothly
    auto kept = pixmapOf(icon, flags);
    dropImage(&icon);
    return kept;
}
__attribute__((used, section("__DATA,__interpose")))
static const struct { decltype(&pixmapOf) use, orig; } buttonIcons = {buttonIcon, pixmapOf};

// Studio connects the same focus and double-click handlers each time a
// script opens. Have Qt keep one listener per sender, signal, receiver and slot.
extern void focusChanged() __asm__("__ZN12QApplication12focusChangedEP7QWidgetS1_");
extern void tabDoubleClicked() __asm__("__ZN7QTabBar19tabBarDoubleClickedEi");
extern void *threadOf(const QObject *) __asm__("__ZNK7QObject6threadEv");
extern void *currentThread() __asm__("__ZN7QThread13currentThreadEv");
extern QMetaObject::Connection qtConnect(const QObject *, void **, const QObject *, void **, void *, int, const int *, const QMetaObject *)
    __asm__("__ZN7QObject11connectImplEPKS_PPvS1_S3_PN9QtPrivate15QSlotObjectBaseEN2Qt14ConnectionTypeEPKiPK11QMetaObject");
static QMetaObject::Connection connectOnce(const QObject *from, void **signal, const QObject *to, void **slot,
                                           void *call, int kind, const int *types, const QMetaObject *meta) {
    if (!kind && slot && to && signal &&
        (*signal == (void *)focusChanged || *signal == (void *)tabDoubleClicked) &&
        threadOf(to) == currentThread() && !strcmp(to->metaObject()->className(), "DocumentPanelManager"))
        kind = 0x80; // Qt::UniqueConnection
    return qtConnect(from, signal, to, slot, call, kind, types, meta);
}
__attribute__((used, section("__DATA,__interpose")))
static const struct { decltype(&qtConnect) use, orig; } docEvents = {connectOnce, qtConnect};
#endif
