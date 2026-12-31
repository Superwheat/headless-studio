// Roblox Studio for Apple silicon, using its own Qt offscreen platform.
#import <AppKit/AppKit.h>
#import <QuartzCore/CAMetalLayer.h>
#import <QuartzCore/CATransaction.h>
#include <CommonCrypto/CommonDigest.h>
#include <crt_externs.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <libproc.h>
#include <mach/mach_vm.h>
#include <netdb.h>
#include <netinet/tcp.h>
#include <objc/runtime.h>
#include <os/lock.h>
#include <poll.h>
#include <pthread.h>
#include <pwd.h>
#include <signal.h>
#include <stdarg.h>
#include <stdatomic.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/xattr.h>
#include <unistd.h>

static NSString *const recovery = @"Library/Application Support/Roblox/RobloxStudio/AutoSaves/Renium_0.rbxl";
static const uint8_t saveAndQuit = 3;

extern int64_t sandbox_extension_consume(const char *token);

// Writes what the driver would have written beside its port. It left all of it here but the copy,
// see leave_note in mac_plugins.rs.
static void tellCopy(NSString *home) {
    NSFileManager *fm = NSFileManager.defaultManager;
    NSData *left = [NSData dataWithContentsOfFile:[home stringByAppendingPathComponent:@"unsaved.json"]];
    NSMutableDictionary *about = left ? [NSJSONSerialization JSONObjectWithData:left
        options:NSJSONReadingMutableContainers error:NULL] : nil;
    NSString *folder = [home stringByAppendingPathComponent:recovery.stringByDeletingLastPathComponent];
    // It has to outlast its place in `about`.
    NSString *file = [[about[@"file"] retain] autorelease], *copy = nil;
    NSDate *made = nil;
    for (NSString *name in [fm contentsOfDirectoryAtPath:folder error:NULL]) {
        NSString *path = [folder stringByAppendingPathComponent:name];
        NSDictionary *info = [fm attributesOfItemAtPath:path error:NULL];
        if (![name.pathExtension isEqualToString:@"rbxl"] || !info.fileSize ||
            (made && [made compare:info.fileModificationDate] > 0)) continue;
        made = info.fileModificationDate;
        copy = path;
    }
    if (!file || !copy) return;
    if (about[@"tokens"] != NSNull.null)
        for (NSString *token in about[@"tokens"]) sandbox_extension_consume(token.UTF8String);
    about[@"file"] = about[@"tokens"] = nil;
    about[@"copy"] = copy;
    // Studio could not save any more. This is one from before.
    if (![copy hasSuffix:recovery]) about[@"age"] = @((long)-made.timeIntervalSinceNow);
    NSData *note = [NSJSONSerialization dataWithJSONObject:about options:0 error:NULL];
    NSString *part = [file stringByAppendingString:@".part"];
    int fd = open(part.fileSystemRepresentation, O_WRONLY | O_CREAT | O_TRUNC, 0600);
    if (fd < 0) return;
    bool whole = write(fd, note.bytes, note.length) == (ssize_t)note.length;
    if (!close(fd) && whole) rename(part.fileSystemRepresentation, file.fileSystemRepresentation);
}

static _Atomic bool alone;
// The driver is gone or somebody ends Studio, which saves the last edits. Nothing may hold that up.
bool driverGone(void) { return alone; }
void saveAgain(void);
// When the driver dies the editor can still save. Wake Qt as for a normal request.
static void saveEdits(bool tells) {
    @autoreleasepool {
        NSString *home = NSHomeDirectory();
        if (![home isEqualToString:@(getenv("RENIUM_EDIT_HOME"))]) return;
        alone = true;
#ifdef RENIUM_LAZY_VIEW
        // The driver can disappear mid-test, including while the game is saving.
        extern bool testRemains(void);
        extern void stopPlaying(void);
        if (testRemains()) {
            uint8_t stop[] = {0, 0, 1};
            NSData *wake = [NSData dataWithBytes:stop length:sizeof stop];
            [wake writeToFile:[home stringByAppendingPathComponent:@"activity"] atomically:NO];
            for (int i = 0; i < 1000 && testRemains(); i++) {
                if (i % 20 == 0) dispatch_async(dispatch_get_main_queue(), ^{ stopPlaying(); });
                usleep(50000);
            }
        }
#endif
        // Changes since the last save, and those that were on their way to a file or to Roblox.
        bool any = false;
        for (NSString *name in @[@"edited", @"edited-saved", @"saving"])
            any |= !access([home stringByAppendingPathComponent:name].fileSystemRepresentation, F_OK);
        if (!any) return;
        NSData *request = [NSData dataWithBytes:&saveAndQuit length:1];
        if (![request writeToFile:[home stringByAppendingPathComponent:@"activity"] atomically:NO]) return;
        // Studio renames the finished file into place. Bound the wait even if Qt has hung.
        const char *path = [home stringByAppendingPathComponent:recovery].fileSystemRepresentation;
        for (int i = 1; i <= 1200 && access(path, F_OK); i++) {
            usleep(50000);
            // While the driver's own save is on its way Studio takes this one without a word and writes nothing.
            if (i % 20 == 0) saveAgain();
        }
        // A driver that is still there moves the copy and tells of it itself.
        if (tells || getppid() == 1) tellCopy(home);
    }
}

// The driver may already have died during launch, or die before the watch is armed.
static void watchParent(void) {
    // macOS hangs up a stopped process group when it loses its parent. Studio must
    // also survive writing to the driver's closed pipes until the save finishes.
    signal(SIGHUP, SIG_IGN);
    signal(SIGPIPE, SIG_IGN);
    pid_t pid = getppid();
    if (pid == 1) _exit(0);
    // One at a time, so that neither end cuts off the other's save.
    dispatch_queue_t queue = dispatch_queue_create(NULL, NULL);
    dispatch_source_t parent = dispatch_source_create(DISPATCH_SOURCE_TYPE_PROC, pid,
                                                      DISPATCH_PROC_EXIT, queue);
    dispatch_source_set_event_handler(parent, ^{ saveEdits(true); _exit(0); });
    dispatch_source_set_registration_handler(parent, ^{
        if (getppid() != pid) _exit(0);
    });
    dispatch_resume(parent);
    // AppKit hands `kill PID` to a queue that nobody serves here, so Studio would go on.
    signal(SIGTERM, SIG_IGN);
    dispatch_source_t end = dispatch_source_create(DISPATCH_SOURCE_TYPE_SIGNAL, SIGTERM, 0, queue);
    dispatch_source_set_event_handler(end, ^{
        const char *edit = getenv("RENIUM_EDIT_HOME");
        if (strcmp(getenv("HOME"), edit)) {
            // At logout the editor and its server can get SIGTERM together.
            // If Edit is stopping the test, let it end its children itself.
            NSString *file = [@(edit) stringByAppendingPathComponent:@"activity"];
            dispatch_after(dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC), queue, ^{
                NSData *activity = [NSData dataWithContentsOfFile:file];
                if (activity.length < 3 || !((const uint8_t *)activity.bytes)[2]) _exit(128 + SIGTERM);
            });
            return;
        }
        saveEdits(false);
        _exit(128 + SIGTERM);
    });
    dispatch_resume(end);
}

// A local server and its players inherit the editor's environment. Keep the
// profile and test place shared, but give each its own command and frame files.
static const char *segments;

// Studio's own settings, such as whether scripts stop at errors. macOS keeps them with a service that
// the sandbox closes, and each program would have only its own. So the editor's lie in this file, too,
// for its servers and players.
static NSString *const preferences = @"preferences.plist";
#define studioDomain CFSTR("com.roblox.RobloxStudio")

// prepare.sh starts each new copy once for macOS's own check of it, and nothing of Studio is to run then.
__attribute__((constructor(101))) static void onlyChecked(void) {
    if (getenv("RENIUM_ONLY_CHECKED")) _exit(0);
}

// Set HOME before Foundation caches it. Studio connects only identical copies
// of the bridge, so a separate tiny plugin supplies the process identity.
__attribute__((constructor)) static void testHome(void) {
    const char *root = getenv("RENIUM_EDIT_HOME");
    if (!root || strcmp(getprogname(), "ReniumEngine")) return;
    segments = getenv("RENIUM_SEGMENTS") ?: root;
    watchParent();
    @autoreleasepool {
        // The user's languages, region and dark mode, which games and plugins can ask for, come from the
        // same service.
        NSDictionary *mac = [NSDictionary dictionaryWithContentsOfFile:@(getenv("RENIUM_PREFERENCES") ?: "")];
        NSMutableDictionary *theirs = [NSMutableDictionary dictionary];
        for (NSString *key in mac)
            if ([key hasPrefix:@"Apple"]) theirs[key] = mac[key];
        CFPreferencesSetMultiple((__bridge CFDictionaryRef)theirs, NULL, kCFPreferencesAnyApplication,
                                 kCFPreferencesCurrentUser, kCFPreferencesAnyHost);
    }
    char **args = *_NSGetArgv();
    // One that Roblox refuses starts itself again to be replaced by a newer one, and would wait
    // forever for an answer nobody can give. The driver gets the newer one, see mac_studio.rs.
    for (int i = 1; i < *_NSGetArgc(); i++)
        if (!strcmp(args[i], "-forceretrystartupupdate")) _exit(0);
    int clients = 0;
    bool child = false;
    for (int i = 1; i + 1 < *_NSGetArgc(); i++) {
        if (!strcmp(args[i], "-editpid")) child = true;
        if (!strcmp(args[i], "-numTestServerPlayersUponStartup")) clients = atoi(args[i+1]);
    }
    if (!child) return;
    char path[PATH_MAX];
    snprintf(path, sizeof(path), "%s/p%d", root, getpid());
    setenv("HOME", path, 1);
    setenv("CFFIXED_USER_HOME", path, 1);
    @autoreleasepool {
        NSString *base = @(getenv("RENIUM_EDIT_HOME")), *home = @(path);
        NSFileManager *fm = NSFileManager.defaultManager;
        NSString *plugins = @"Documents/Roblox/Plugins";
        NSString *source = [base stringByAppendingPathComponent:plugins];
        NSString *dir = [home stringByAppendingPathComponent:plugins];
        [fm createDirectoryAtPath:dir withIntermediateDirectories:YES attributes:nil error:NULL];
        // The driver may have to end this test before its plugin connects.
        // The sandbox admits this file but not Foundation's replacement directory.
        struct rusage_info_v4 info;
        if (!proc_pid_rusage(getpid(), RUSAGE_INFO_V4, (rusage_info_t *)&info))
            [@(info.ri_proc_start_abstime).stringValue writeToFile:[home stringByAppendingPathComponent:@"started"]
                                                      atomically:NO encoding:NSUTF8StringEncoding error:NULL];
        NSString *server = @"Documents/Roblox/server.rbxl";
        [fm createSymbolicLinkAtPath:[home stringByAppendingPathComponent:server]
                 withDestinationPath:[base stringByAppendingPathComponent:server] error:NULL];
        // The settings of plugins, by account.
        for (NSString *account in [fm contentsOfDirectoryAtPath:[base stringByAppendingPathComponent:@"Documents/Roblox"] error:NULL]) {
            if (account.longLongValue <= 0) continue;
            NSString *folder = [@"Documents/Roblox" stringByAppendingPathComponent:account];
            [fm createSymbolicLinkAtPath:[home stringByAppendingPathComponent:folder]
                     withDestinationPath:[base stringByAppendingPathComponent:folder] error:NULL];
        }
        // A device change can save the editor's PluginsDir even while a child
        // starts. Each child also clears its temporary captures at startup.
        NSString *settings = @"Library/Roblox/GlobalSettings_13.xml";
        for (NSString *folder in @[@"Library", @"Library/Roblox"]) {
            NSString *from = [base stringByAppendingPathComponent:folder];
            NSString *to = [home stringByAppendingPathComponent:folder];
            [fm createDirectoryAtPath:to withIntermediateDirectories:NO attributes:nil error:NULL];
            for (NSString *file in [fm contentsOfDirectoryAtPath:from error:NULL]) {
                NSString *path = [folder stringByAppendingPathComponent:file];
                if ([path isEqualToString:@"Library/Roblox"] || [path isEqualToString:settings] ||
                    [path isEqualToString:@"Library/Roblox/tmp-capture-storage"]) continue;
                [fm createSymbolicLinkAtPath:[to stringByAppendingPathComponent:file]
                         withDestinationPath:[from stringByAppendingPathComponent:file] error:NULL];
            }
        }
        NSMutableString *xml = [NSMutableString stringWithContentsOfFile:[base stringByAppendingPathComponent:settings]
                                                               encoding:NSUTF8StringEncoding error:nil];
        [xml replaceOccurrencesOfString:@"<QDir name=\"PluginsDir\">[^<]*</QDir>" withString:@""
                                options:NSRegularExpressionSearch range:NSMakeRange(0, xml.length)];
        [xml writeToFile:[home stringByAppendingPathComponent:settings] atomically:NO encoding:NSUTF8StringEncoding error:nil];
        NSString *identity = @"ReniumHeadlessPid.lua";
        for (NSString *file in [fm contentsOfDirectoryAtPath:source error:NULL]) {
            if ([file isEqualToString:identity]) continue;
            [fm linkItemAtPath:[source stringByAppendingPathComponent:file]
                        toPath:[dir stringByAppendingPathComponent:file] error:NULL];
        }
        NSString *code = [NSString stringWithFormat:@"local t = game:GetService('StudioTestService') "
                          "t:SetAttribute('ReniumClients', %d) t:SetAttribute('ReniumProcess', %d)", clients, getpid()];
        [code writeToFile:[dir stringByAppendingPathComponent:identity] atomically:NO
                 encoding:NSUTF8StringEncoding error:NULL];
        NSDictionary *own = [NSDictionary dictionaryWithContentsOfFile:[base stringByAppendingPathComponent:preferences]];
        if (own) CFPreferencesSetMultiple((__bridge CFDictionaryRef)own, NULL, studioDomain,
                                          kCFPreferencesCurrentUser, kCFPreferencesAnyHost);
    }
}

#define REPLACE(fn) __attribute__((used, section("__DATA,__interpose"))) \
    static const struct { __typeof__(&fn) use, orig; } pair_##fn = { local_##fn, fn }

// The sandbox keeps machine-wide shared memory closed. Editors using this
// copy of Studio, their servers and players share its startup settings.
// Studio unlinks both segments when the last one quits.
// macOS also calls shm_open before malloc and this library have started.
static bool segment(const char *name, char path[PATH_MAX]) {
    return segments && strlen(name) == 30 && strspn(name, "0123456789abcdef") == 30 &&
           (size_t)snprintf(path, PATH_MAX, "%s/shm-%s", segments, name) < PATH_MAX;
}
static int local_shm_open(const char *name, int flags, ...) {
    char path[PATH_MAX];
    if (segment(name, path)) return open(path, flags | O_CLOEXEC | O_NOFOLLOW, 0600);
    if (!(flags & O_CREAT)) return shm_open(name, flags);
    va_list args;
    va_start(args, flags);
    int mode = va_arg(args, int);
    va_end(args);
    return shm_open(name, flags, mode);
}
REPLACE(shm_open);
static int local_shm_unlink(const char *name) {
    char path[PATH_MAX];
    return segment(name, path) ? unlink(path) : shm_unlink(name);
}
REPLACE(shm_unlink);

static atomic_bool preferred;
static void local_CFPreferencesSetValue(CFStringRef key, CFPropertyListRef value, CFStringRef app,
                                        CFStringRef user, CFStringRef host) {
    // At startup Qt clears hundreds of syntax colors. Even deleting an absent
    // key waits for a reply from macOS, while checking it reads the local copy.
    bool studio = CFEqual(app, studioDomain);
    if (studio && !value) {
        CFPropertyListRef old = CFPreferencesCopyValue(key, app, user, host);
        if (!old) return;
        CFRelease(old);
    }
    CFPreferencesSetValue(key, value, app, user, host);
    if (studio) preferred = true;
}
REPLACE(CFPreferencesSetValue);
// Qt asks for this after each of Studio's changes.
static Boolean local_CFPreferencesSynchronize(CFStringRef app, CFStringRef user, CFStringRef host) {
    Boolean done = CFPreferencesSynchronize(app, user, host);
    const char *root = getenv("RENIUM_EDIT_HOME"), *home = getenv("HOME");
    if (!root || !home || strcmp(root, home) || !atomic_exchange(&preferred, false)) return done;
    static os_unfair_lock lock = OS_UNFAIR_LOCK_INIT;
    os_unfair_lock_lock(&lock);
    @autoreleasepool {
        NSDictionary *own = CFBridgingRelease(CFPreferencesCopyMultiple(NULL, studioDomain, kCFPreferencesCurrentUser,
                                                                        kCFPreferencesAnyHost));
        NSString *to = [@(root) stringByAppendingPathComponent:preferences], *next = [to stringByAppendingString:@".new"];
        if ([own writeToFile:next atomically:NO]) rename(next.fileSystemRepresentation, to.fileSystemRepresentation);
    }
    os_unfair_lock_unlock(&lock);
    return done;
}
REPLACE(CFPreferencesSynchronize);

// pages.py gives only the verified allocator this private name.
static _Atomic(uintptr_t) mapHere, mapAgain, decommitHere;
static bool (*_Atomic allocated)(const void *);
__attribute__((constructor)) static void findAllocator(void) {
    Dl_info info;
    if (!dladdr(dlsym(RTLD_DEFAULT, "mi_free"), &info)) return;
    const char *name = strrchr(info.dli_fname, '/');
    if (!name || strcmp(name, "/librenium-mi.dylib")) return;
    const char *calls = getenv("RENIUM_MI_CALLS");
    unsigned first, next, release;
    if (!calls || sscanf(calls, "%x,%x,%x", &first, &next, &release) != 3) return;
    uintptr_t base = (uintptr_t)info.dli_fbase;
    mapHere = base + first;
    mapAgain = base + next;
    decommitHere = base + release;
    allocated = dlsym(RTLD_DEFAULT, "mi_is_in_heap_region");
}

static const size_t slice = 64 * 1024;

// One live slice can keep an arena's unmapped pages in RAM. Split a new
// private arena before its first touch. Replacing every other 64 KiB slice
// gives both it and its neighbours separate VM objects.
static void *local_mmap(void *addr, size_t size, int prot, int flags, int fd, off_t offset) {
    void *result = mmap(addr, size, prot, flags, fd, offset);
    if (result == MAP_FAILED || size < 1024 * 1024 || prot != (PROT_READ | PROT_WRITE) ||
        flags != (MAP_PRIVATE | MAP_ANON | MAP_NORESERVE)) return result;
    uintptr_t caller = (uintptr_t)__builtin_return_address(0);
    if (caller != mapHere && caller != mapAgain) return result;
    uintptr_t start = (uintptr_t)result, first = start + slice - start % slice;
    for (uintptr_t at = first; at + slice <= start + size; at += 2 * slice) {
        if (mmap((void *)at, slice, prot, flags | MAP_FIXED, fd, 0) == MAP_FAILED) {
            munmap(result, size);
            return mmap(addr, size, prot, flags, fd, offset);
        }
    }
    return result;
}
REPLACE(mmap);

// Under compression MADV_FREE_REUSABLE can succeed yet leave dirty pages
// charged to Studio. Keep the reservation and give it fresh, demand-zero
// backing while the allocator still owns the range exclusively. Its OS
// decommit routine calls madvise with whole, released pages.
static int local_madvise(void *address, size_t size, int advice) {
    if (advice == MADV_FREE_REUSABLE && (uintptr_t)__builtin_return_address(0) == decommitHere) {
        mach_vm_address_t base = (uintptr_t)address;
        int flags = VM_FLAGS_FIXED | VM_FLAGS_OVERWRITE | VM_MAKE_TAG(VM_MEMORY_APPLICATION_SPECIFIC_1);
        // Keep the slices separate when a whole run goes back to the allocator.
        mach_vm_address_t end = base + size;
        while (base < end) {
            size_t length = MIN(end - base, slice - base % slice);
            if (mach_vm_allocate(mach_task_self(), &base, length, flags) != KERN_SUCCESS)
                return madvise(address, size, advice);
            base += length;
        }
        return 0;
    }
    return madvise(address, size, advice);
}
REPLACE(madvise);

// Studio clears large pools, grids and tables right after it allocates or maps them, and
// most stay nearly empty. Writing zeros would make every page count. The allocator's own
// memory, which nothing else maps, gets fresh pages. Elsewhere, only the pages that macOS
// doesn't call private and never written are cleared: the others are zero already.
// Qt's first allocation runs Studio's profiler before this library starts.
static void local_bzero(void *bytes, size_t size) {
    uintptr_t at = (uintptr_t)bytes, end = at + size, last = trunc_page(end);
    if (size >= 128 * 1024) {
        mach_vm_address_t first = round_page(at);
        bool (*ours)(const void *) = allocated;
        int flags = VM_FLAGS_FIXED | VM_FLAGS_OVERWRITE | VM_MAKE_TAG(VM_MEMORY_APPLICATION_SPECIFIC_1);
        if (ours && ours(bytes) &&
            !mach_vm_allocate(mach_task_self(), &first, last - first, flags)) {
            bzero(bytes, first - at);
            at = last;
        } else {
            char state[1024];
            while (at < end) {
                uintptr_t page = trunc_page(at);
                size_t length = MIN(round_page(end) - page, sizeof state * PAGE_SIZE);
                if (mincore((void *)page, length, state)) break;
                for (size_t i = 0; i < length / PAGE_SIZE; ++i, at = page) {
                    page = MIN(page + PAGE_SIZE, end);
                    if ((unsigned char)state[i] != MINCORE_ANONYMOUS) bzero((void *)at, page - at);
                }
            }
        }
    }
    bzero((void *)at, end - at);
}
REPLACE(bzero);

// Studio can reuse a filename, even during the same test.
// Check the linked file itself, without loading another sound into memory.
static bool sameSound(const char *path, const char *bytes, size_t length) {
    int fd = open(path, O_RDONLY | O_NONBLOCK | O_NOFOLLOW | O_CLOEXEC);
    if (fd < 0) return false;
    struct stat s;
    bool same = !fstat(fd, &s) && S_ISREG(s.st_mode) && s.st_size == length;
    char part[8192];
    while (same && length) {
        size_t n = MIN(sizeof part, length);
        same = read(fd, part, n) == (ssize_t)n && !memcmp(part, bytes, n);
        bytes += n;
        length -= n;
    }
    close(fd);
    return same;
}

// Studio plays a long sound from a file of its own and writes that again for every side of every
// test: 220 MB a test in one finished game, more than anything else headless puts on the disk.
// The place being edited has the same files, so give one of those another name instead.
// Studio deletes its name as before. The bytes go with the last one.
static size_t local_fwrite(const void *bytes, size_t size, size_t count, FILE *file) {
    char path[PATH_MAX], next[PATH_MAX + 1];
    size_t length = size * count;
    if (length < 4096 || fcntl(fileno(file), F_GETPATH, path) || !strstr(path, "/Roblox/sounds/RBX") || ftello(file))
        return fwrite(bytes, size, count, file);
    // Keep only the filename on the private session directory. Even a server
    // or player in another process can use it, and it keeps no sound alive.
    const char *root = getenv("RENIUM_EDIT_HOME");
    if (!root) return fwrite(bytes, size, count, file);
    unsigned char sum[CC_SHA256_DIGEST_LENGTH];
    CC_SHA256(bytes, (CC_LONG)length, sum);
    char key[sizeof "renium.sound." + 2 * sizeof sum] = "renium.sound.";
    for (size_t i = 0, prefix = strlen(key); i < sizeof sum; ++i)
        snprintf(key + prefix + 2 * i, 3, "%02x", sum[i]);
    const char *leaf = strrchr(path, '/') + 1;
    size_t dir = leaf - path;
    char same[PATH_MAX];
    ssize_t n = getxattr(root, key, same + dir, sizeof same - dir - 1, 0, XATTR_NOFOLLOW);
    if (n >= 3 && (size_t)n < sizeof same - dir && !memcmp(same + dir, "RBX", 3) && !memchr(same + dir, '/', n)) {
        memcpy(same, path, dir);
        same[dir + n] = 0;
        snprintf(next, sizeof next, "%s.", path);
        if (!link(same, next)) {
            if (sameSound(next, bytes, length) && !rename(next, path)) return count;
            unlink(next);
        }
    }
    size_t written = fwrite(bytes, size, count, file);
    if (written == count) setxattr(root, key, leaf, strlen(leaf), 0, XATTR_NOFOLLOW);
    return written;
}
REPLACE(fwrite);

// What outlives a test lies scattered in the allocator's 512 KiB ranges, which hold
// blocks of 8 to 64 KiB. At rest, take the free blocks between, as any code may with
// malloc, give macOS the pages that lie wholly in them and keep the blocks until the
// next request. They come back as demand-zero pages, as after a decommit.
static struct Hole { uintptr_t at; size_t size, count; } *holes;
static size_t holeCount;
static bool wholeRange(uintptr_t start, size_t size, size_t count) {
    // Naturally aligned 8 and 16 KiB blocks start one block into the range.
    size_t offset = start & 0xffff;
    return (offset < 4096 || offset == size) && count == (128 * 1024 - offset) / size;
}
void reniumHoles(bool give) {
    enum { MOST = 8192 };
    void *(*take)(size_t) = dlsym(RTLD_DEFAULT, "mi_malloc");
    void (*back)(void *) = dlsym(RTLD_DEFAULT, "mi_free");
    size_t (*usable)(const void *) = dlsym(RTLD_DEFAULT, "mi_usable_size");
    if (!decommitHere) return;
    for (size_t i = 0; i < holeCount; i++)
        for (size_t k = 0; k < holes[i].count; k++) back((void *)(holes[i].at + k * holes[i].size));
    holeCount = 0;
    if (!give) return;
    static uintptr_t blocks[MOST];
    static struct Hole found[MOST];
    holes = found;
    for (size_t size = 8192; size <= 65536; size++) {
        // Free blocks come first. A new range follows, which gives its blocks in order.
        size_t n = 0, row = 0;
        for (int new = 0; new < 2 && n < MOST; new += wholeRange(blocks[n - row], size, row)) {
            uintptr_t block = (uintptr_t)take(size);
            if (!block) break;
            size = usable((void *)block);
            row = n && blocks[n - 1] + size == block ? row + 1 : 1;
            blocks[n++] = block;
        }
        qsort_b(blocks, n, sizeof *blocks, ^(const void *a, const void *b) {
            uintptr_t x = *(const uintptr_t *)a, y = *(const uintptr_t *)b;
            return x < y ? -1 : x > y;
        });
        for (size_t i = 0, end; i < n; i = end) {
            for (end = i + 1; end < n && blocks[end - 1] + size == blocks[end]; end++) {}
            mach_vm_address_t from = round_page(blocks[i]), to = trunc_page(blocks[end - 1] + size);
            size_t first = i + (from - blocks[i]) / size, last = to > from ? i + (to - blocks[i] + size - 1) / size : first;
            if (wholeRange(blocks[i], size, end - i) || last == first || holeCount == MOST ||
                mach_vm_allocate(mach_task_self(), &from, to - from, VM_FLAGS_FIXED | VM_FLAGS_OVERWRITE |
                                 VM_MAKE_TAG(VM_MEMORY_APPLICATION_SPECIFIC_1)) != KERN_SUCCESS) first = last = i;
            else holes[holeCount++] = (struct Hole){blocks[first], size, last - first};
            for (size_t k = i; k < end; k++) if (k < first || k >= last) back((void *)blocks[k]);
        }
    }
}

// Studio asks the account database directly, ignoring HOME and CFFIXED_USER_HOME.
static struct passwd *local_getpwuid(uid_t uid) {
    struct passwd *p = getpwuid(uid);
    if (p && uid == getuid()) p->pw_dir = getenv("HOME");
    return p;
}
static int local_getpwuid_r(uid_t uid, struct passwd *p, char *buf, size_t n, struct passwd **out) {
    int result = getpwuid_r(uid, p, buf, n, out);
    if (!result && *out && uid == getuid()) p->pw_dir = getenv("HOME");
    return result;
}
REPLACE(getpwuid);
REPLACE(getpwuid_r);

// Metal asks Darwin for the user's cache outside the sandbox. Give it
// the private cache shared by sessions so it can reuse compiled shaders.
static size_t local_confstr(int name, char *buf, size_t size) {
    if (name != _CS_DARWIN_USER_CACHE_DIR || !segments) return confstr(name, buf, size);
    return snprintf(buf, size, "%s/Library/Caches/", getenv("RENIUM_EDIT_HOME")) + 1;
}
REPLACE(confstr);

// It takes REPLACE from here.
#include "sockets.h"
// The game server looks up this Mac by name before it starts. Multicast DNS
// can take 35 s in the sandbox. The only clients here are on this Mac.
static int local_getaddrinfo(const char *node, const char *service, const struct addrinfo *hints,
                             struct addrinfo **out) {
    char host[256];
    if (node && !gethostname(host, sizeof host) && !strcasecmp(host, node)) node = "localhost";
    // Our driver, which renews the sign-in, goes by Roblox's name. See mac_renewals.rs.
    const char *renewals = getenv("RENIUM_RENEWALS");
    snprintf(host, sizeof host, "http://%s:%s/", node ? node : "", service ? service : "");
    if (renewals && !strncmp(renewals, host, strlen(host))) node = "127.0.0.1";
    int error = getaddrinfo(node, service, hints, out);
    // curl can try the next address while a connection stalls. Give it the same one
    // again when there is only one, including for the settings every Studio starts with.
    if (error || !node || !ends(node, ".roblox.com") || (*out)->ai_next) return error;
    if (ends(node, "cdn.roblox.com") && strcasecmp(node, "clientsettingscdn.roblox.com")) return error;
    for (int i = 1; i < 12; i++) {
        struct addrinfo *again = malloc(sizeof *again); // freeaddrinfo frees each by itself
        *again = **out;
        again->ai_canonname = NULL;
        again->ai_addr = memcpy(malloc(again->ai_addrlen), again->ai_addr, again->ai_addrlen);
        (*out)->ai_next = again;
    }
    return 0;
}
REPLACE(getaddrinfo);

// Studio's named locks are locked files, which all Studios of a person share. macOS looks only at
// whole processes: when each of two holds one lock and another thread waits for the other's, it
// calls that a deadlock, though both locks are about to be free. Studio ends itself over that.
static int local_fcntl(int fd, int command, ...) {
    va_list list;
    va_start(list, command);
    void *argument = va_arg(list, void *);
    va_end(list);
    int result = fcntl(fd, command, argument);
    for (int i = 0; result < 0 && errno == EDEADLK && command == F_SETLKW && i < 2000; i++) {
        usleep(10000);
        result = fcntl(fd, command, argument);
    }
    return result;
}
REPLACE(fcntl);

// What stays gets pages of its own.
#ifdef RENIUM_LAZY_VIEW
extern id lasting(id (^work)(void));
#else
static id lasting(id (^work)(void)) { return work(); }
#endif

// Studio's workers have no autorelease pool, and neither do its tasks on the main thread.
// In every test they ask for the cameras, for other running copies and which app is in
// front, and all that Apple's frameworks create for the answer stayed until exit.
// Release it with the call and keep each thread's latest answer.
static void keepLatest(Class class, SEL name) {
    Method method = class_getInstanceMethod(class, name);
    if (!method) return;
    __block pthread_key_t latest;
    if (pthread_key_create(&latest, (void (*)(void *))CFRelease)) return;
    id (*ask)(id, SEL, void *) = (id (*)(id, SEL, void *))method_getImplementation(method);
    class_replaceMethod(class, name, imp_implementationWithBlock(^id(id self, void *value) {
        @autoreleasepool {
            id answer = [lasting(^{ return ask(self, name, value); }) retain];
            [(id)pthread_getspecific(latest) release];
            pthread_setspecific(latest, answer);
            return answer;
        }
    }), method_getTypeEncoding(method));
}
// Callers built with ARC take the answer over at once, so nothing has to keep it. `plain`
// is for a method that returns no object, or one that is the caller's already. Studio's
// workers never let go of a text whose characters they read, so it lies with what stays.
// The caller only takes an answer over from the last jump of the function it called, so
// the block, which would keep that function's frame, is in one of its own.
extern id objc_autoreleaseReturnValue(id);
typedef id (*Ask)(id, SEL, void *, void *);
__attribute__((noinline)) static id askInPool(Ask ask, id self, SEL name, void *first, void *second, bool plain) {
    @autoreleasepool {
        id answer = lasting(^{ return ask(self, name, first, second); });
        return plain ? answer : [answer retain];
    }
}
static void ownPool(Class class, SEL name, bool plain) {
    Method method = class_getInstanceMethod(class, name);
    if (!method) return;
    Ask ask = (Ask)method_getImplementation(method);
    class_replaceMethod(class, name, imp_implementationWithBlock(^id(id self, void *first, void *second) {
        id answer = askInPool(ask, self, name, first, second, plain);
        return plain ? answer : objc_autoreleaseReturnValue(answer);
    }), method_getTypeEncoding(method));
}
__attribute__((constructor)) static void keepLatestAnswers(void) {
    if (strcmp(getprogname(), "ReniumEngine")) return;
    // In every test Studio looks for its local secrets among the cookies and sends
    // messages of its own to the main thread.
    ownPool(object_getClass([NSURLComponents alloc]), @selector(init), true);
    NSURLComponents *components = [NSURLComponents new]; // of a class of its own
    ownPool(object_getClass(components), @selector(URL), false);
    ownPool(object_getClass(components), @selector(setPath:), true);
    [components release];
    ownPool(object_getClass(NSURLComponents.class), @selector(componentsWithURL:resolvingAgainstBaseURL:), false);
    ownPool(object_getClass(objc_getClass("RBMessageBus")), sel_getUid("deserializeMessageParams:"), false);
    // A view that goes takes back what it asked AppKit to tell it.
    ownPool(objc_getClass("_NSLocalEventObserver"), sel_getUid("recomputeObserverMask"), true);
    // The first use of AVCaptureDevice copies its methods from this class.
    ownPool(object_getClass(objc_getClass("AVCaptureDevice_Tundra")), sel_getUid("authorizationStatusForMediaType:"), true);
    keepLatest(NSWorkspace.class, @selector(frontmostApplication));
    keepLatest(object_getClass(NSRunningApplication.class), @selector(runningApplicationsWithBundleIdentifier:));
    keepLatest(object_getClass(objc_getClass("RTCCameraVideoCapturer")), sel_getUid("captureDevices"));
}

// Offscreen Qt reports an active foreground app. In idle Edit, let it service
// events in short bursts. A command wakes the main thread immediately.
static _Atomic bool resting;
static _Atomic uint8_t requested;
// Studio refuses to save from when it begins a copy until that has its file.
void saveAgain(void) {
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 50 * NSEC_PER_MSEC), dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0),
                   ^{ requested = saveAndQuit; });
}
extern void reniumCommand(NSString *);
static bool canPause;
static dispatch_semaphore_t wake;
static _Atomic uint64_t busy;
// Deliver the work and its reply in whole steps. Several calls can queue
// together, so only the first one has to wake Qt.
void needSteps(unsigned ms) {
    if (!resting || !canPause) return;
    uint64_t now = clock_gettime_nsec_np(CLOCK_MONOTONIC);
    uint64_t end = now + ms * NSEC_PER_MSEC, old = busy;
    while (old < end && !atomic_compare_exchange_weak(&busy, &old, end)) {}
    if (old <= now) dispatch_semaphore_signal(wake);
}

// A plugin can ask Studio for work on the main thread (e.g. SetDeviceAsync)
// without a driver request or any traffic. Wake Qt once the call is queued.
extern bool invoke(void *, void *, int, void *)
    __asm__("__ZN11QMetaObject16invokeMethodImplEP7QObjectPN9QtPrivate15QSlotObjectBaseEN2Qt14ConnectionTypeEPv");
static bool local_invoke(void *receiver, void *slot, int type, void *arg) {
    bool ok = invoke(receiver, slot, type, arg);
    if (ok && type == 2) needSteps(100); // Qt::QueuedConnection
    return ok;
}
REPLACE(invoke);
static bool (*login)(void);
extern bool notify(void *, void *, void *) __asm__("__ZN12QApplication6notifyEP7QObjectP6QEvent");
extern void appState(int, bool)
    __asm__("__ZN22QWindowSystemInterface29handleApplicationStateChangedINS_20AsynchronousDeliveryEEEvN2Qt16ApplicationStateEb");
extern void *activeWindow(void) __asm__("__ZN12QApplication12activeWindowEv");
extern uintptr_t widgetId(const void *) __asm__("__ZNK7QWidget5winIdEv");
extern void *findWidget(uintptr_t) __asm__("__ZN7QWidget4findEy");
extern void minimize(void *) __asm__("__ZN7QWidget13showMinimizedEv");
extern void restore(void *) __asm__("__ZN7QWidget10showNormalEv");
extern void *pictureOf(const void *) __asm__("__ZNK7QWidget12backingStoreEv");
extern void resizePicture(void *, const uint64_t *) __asm__("__ZN13QBackingStore6resizeERK5QSize");
extern uint64_t pictureSize(const void *) __asm__("__ZNK13QBackingStore4sizeEv");
// A QList. C++ returns one through a pointer, as C does a struct of this size.
struct Windows { struct { _Atomic int owners; int room, first, last; void *each[]; } *list; uint64_t none[2]; };
extern struct Windows allWindows(void) __asm__("__ZN12QApplication15topLevelWidgetsEv");
extern void freeList(void *) __asm__("__ZN9QListData7disposeEPNS_4DataE");
static void retireViews(void);
// Qt's cache of icons at every size, up to 10 MB. Each test adds its own.
extern void forgetPictures(void) __asm__("__ZN12QPixmapCache5clearEv");
extern void forgetPictureKeys(void) __asm__("__ZN12QPixmapCache20flushDetachedPixmapsEv");
#ifdef RENIUM_LAZY_VIEW
extern bool endPacks(void);
extern void askScripts(void), askToCollect(void), collectWhenAsked(void), emptyPools(void), endWaits(void), putStacksAway(void), testStops(void),
    sharePages(void);
#endif
#ifdef RENIUM_LAZY_VIEW
static uint64_t beat;
// The next step for listeners alone, if it is due. False if Studio itself has
// something to do.
static bool step(uint64_t now) {
    extern bool lightStep(void);
    if (now < beat) return true;
    beat += NSEC_PER_SEC / 60;
    if (beat <= now) beat = now + NSEC_PER_SEC / 60;
    return lightStep();
}
#endif
// Until a request, traffic or 850 ms from now.
static void rest(uint64_t now) {
#ifdef RENIUM_LAZY_VIEW
    for (uint64_t end = now + 850 * NSEC_PER_MSEC; now < end; now = clock_gettime_nsec_np(CLOCK_MONOTONIC)) {
        if (!step(now) || !dispatch_semaphore_wait(wake, dispatch_time(DISPATCH_TIME_NOW, beat - now))) return;
    }
#else
    dispatch_semaphore_wait(wake, dispatch_time(DISPATCH_TIME_NOW, 850 * NSEC_PER_MSEC));
#endif
}

// How many events are being delivered, and how many were when Qt last looked for new
// ones. Studio can hold the place's lock while it delivers one event within another,
// and any command of its interface ends the process then.
static int delivering, waited;

// Qt paints hidden windows too, 1.8 MiB for the main one in every process. Nobody sees
// them, and a capture takes what Metal drew. So a picture holds one pixel, and Qt, which
// paints the whole window again when the size differs, finds the size it asked for.
static void local_resizePicture(void *picture, const uint64_t *size) {
    const uint64_t asked = *size, one = 1ull << 32 | 1;
    resizePicture(picture, &one);
    (*(uint64_t **)picture)[4] = asked; // QBackingStorePrivate::size
    if (pictureSize(picture) != asked) resizePicture(picture, &asked);
}
REPLACE(resizePicture);

// Offscreen Qt lists every window that was drawn into the main window's
// picture, also those of tests that are over, until the picture gets a size.
static void forgetWindows(void) {
    struct Windows windows = allWindows();
    for (int i = windows.list->first; i < windows.list->last; i++) {
        void *picture = pictureOf(windows.list->each[i]);
        const uint64_t size = picture ? pictureSize(picture) : 0;
        if (picture) local_resizePicture(picture, &size);
    }
    if (windows.list->owners > 0 && !--windows.list->owners) freeList(windows.list);
}

static bool deliver(void *app, void *receiver, void *event) {
    if (!pthread_main_np()) return notify(app, receiver, event);
    if (delivering == waited) {
        static uint64_t next;
        static uintptr_t minimized;
        static bool rested;
        if (login && !login()) login = NULL;
        extern void answerPrompts(void *, void *);
        answerPrompts(receiver, event);
        bool idle = resting;
#ifdef RENIUM_LAZY_VIEW
        extern bool drawWhenNeeded(bool);
        if (drawWhenNeeded(idle)) idle = false;
#endif
        if (requested) reniumCommand(atomic_exchange(&requested, 0) == saveAndQuit ? recovery : nil);
        // Dispatch can re-enter notify, or the widget can go away while idle.
        bool rests = idle && !rested;
        rested = idle;
        if (rests) {
            retireViews();
            forgetPictures();
            forgetPictureKeys(); // clear invalidates the keys but leaves them in Qt's table.
            forgetWindows();
        }
        uint64_t now = clock_gettime_nsec_np(CLOCK_MONOTONIC);
        // Let Qt stop painting the idle editor. That also stops RenderStepped,
        // which another plugin can wait for, as rbx's does before a picture.
        if (idle && canPause && !minimized) {
            void *window = activeWindow();
            if (window) {
                minimized = widgetId(window);
                minimize(window);
            }
        } else if (!idle && minimized) {
            void *window = findWidget(minimized);
            minimized = 0;
            if (window) restore(window);
        }
#ifdef RENIUM_LAZY_VIEW
        extern bool recoverWhenDue(uint64_t, void *, bool);
        if (recoverWhenDue(now, ((unsigned short *)event)[8] == 1 ? receiver : NULL, !resting)) return true; // QEvent::Timer
        if (idle) collectWhenAsked();
#endif
        if (idle && canPause) {
            if (now >= next && now >= busy) {
                rest(now);
                next = clock_gettime_nsec_np(CLOCK_MONOTONIC) + 2 * NSEC_PER_MSEC;
            }
#ifdef RENIUM_LAZY_VIEW
            else step(now);
#endif
        }
    }
#ifdef RENIUM_LAZY_VIEW
    extern void quitStudio(void);
    if (receiver == app && ((unsigned short *)event)[8] == 20) { // QEvent::Quit
        quitStudio();
        return true;
    }
#endif
    ++delivering;
    bool result = notify(app, receiver, event);
    --delivering;
    if (waited > delivering) waited = delivering;
    return result;
}
// Cocoa's event loop empties an autorelease pool on every turn. Offscreen Qt's has none, so
// each test that drew left its commands, its shaders' names and 130 texture descriptions.
static bool local_notify(void *app, void *receiver, void *event) {
    @autoreleasepool { return deliver(app, receiver, event); }
}
REPLACE(notify);

// Studio and macOS's own frameworks leave work for the main thread on its
// dispatch queue and run loop, which Cocoa's event loop serves. Offscreen Qt
// has a loop of its own, so serve them here, whenever that one looks for events.
static void serveMain(void *caller) {
    static void *loop;
    static uint64_t next;
    if (caller != loop) {
        Dl_info info;
        if (loop || !dladdr(caller, &info) || !info.dli_sname || !strstr(info.dli_sname, "QEventDispatcherUNIX")) return;
        loop = caller;
    }
    waited = delivering;
    uint64_t now = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
    if (now < next) return;
    @autoreleasepool { CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0, false); }
    next = clock_gettime_nsec_np(CLOCK_UPTIME_RAW) + 2 * NSEC_PER_MSEC;
}

#ifdef RENIUM_LAZY_VIEW
// Something came from a program on this Mac, for a plugin such as rbx's. Our driver, which asks
// for nothing most of the time, says by itself when it does.
extern void worked(void);
static void noteWork(const struct pollfd *fds, nfds_t count) {
    static _Atomic int driver;
    if (!driver) driver = getenv("RENIUM_PORT") ? atoi(getenv("RENIUM_PORT")) : -1;
    for (nfds_t i = 0; i < count; i++) {
        struct sockaddr_storage from;
        if (!(fds[i].revents & POLLIN) || getpeername(fds[i].fd, (struct sockaddr *)&from, &(socklen_t){sizeof from})) continue;
        struct sockaddr_in *v4 = (void *)&from;
        struct sockaddr_in6 *v6 = (void *)&from;
        bool here = from.ss_family == AF_INET ? ntohl(v4->sin_addr.s_addr) >> 24 == 127
                  : from.ss_family == AF_INET6 && (IN6_IS_ADDR_LOOPBACK(&v6->sin6_addr) ||
                                                   (IN6_IS_ADDR_V4MAPPED(&v6->sin6_addr) && v6->sin6_addr.s6_addr[12] == 127));
        if (here && ntohs(v4->sin_port) != driver) return worked();
    }
}
#endif

// Bundled assets (e.g. CreateEditableImageAsync) never reach poll.
static FILE *local_fopen(const char *path, const char *mode) {
    FILE *file = fopen(path, mode);
    if (file && *mode == 'r' && !pthread_main_np() && strstr(path, "/content/")) needSteps(100);
    return file;
}
REPLACE(fopen);

// Keep zero-time readiness checks intact. Incoming traffic still wakes poll.
extern int restForWeb(int);
static int local_poll(struct pollfd *fds, nfds_t count, int ms) {
    polls = true;
#ifdef RENIUM_LAZY_VIEW
    ms = restForWeb(ms);
#endif
    if (pthread_main_np()) serveMain((*(void ***)__builtin_frame_address(0))[1]); // who called qt_safe_poll
    if (resting && ms > 0 && ms < 40) ms = 40;
    int ready = (quiets ? pollQuiet : hellos ? pollBeside : poll)(fds, count, ms);
#ifdef RENIUM_LAZY_VIEW
    if (ready > 0 && canPause && !pthread_main_np()) noteWork(fds, count);
#endif
    if (ready > 0 && !pthread_main_np()) needSteps(100);
    return ready;
}
REPLACE(poll);

// The main thread still tears down what it no longer needs when Studio comes to rest. Tasks that
// wait for the web end later, up to a minute after a test. What they leave would stay until the
// next rest, so clean up again after them.
static _Atomic unsigned rests;
static dispatch_queue_t space;
#ifdef RENIUM_LAZY_VIEW
// The same while a test runs, once its scripts let go of something. A server and players never rest.
void returnPages(void) {
    if (!space) return;
    askToCollect();
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC / 4), space, ^{
        if (resting) return;
        putStacksAway();
        reniumHoles(true);
        sharePages();
    });
}
// A late texture reply can outlive the last scheduled cleanup. Only check
// again while a test place still has other owners and Edit stays at rest.
static void finishPacks(unsigned rest) {
    if (rest == rests && endPacks())
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC), space, ^{ finishPacks(rest); });
}
#endif
static void cleanUp(unsigned rest, int seconds) {
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, seconds * NSEC_PER_SEC), space, ^{
        if (rest != rests) return;
#ifdef RENIUM_LAZY_VIEW
        endWaits();
        if (seconds == 1) finishPacks(rest);
        emptyPools();
        askToCollect();
        putStacksAway();
#endif
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC / 4), space, ^{
            if (rest != rests) return;
            reniumHoles(true);
#ifdef RENIUM_LAZY_VIEW
            sharePages();
            if (seconds < 60) cleanUp(rest, seconds == 1 ? 8 : 60);
#endif
        });
    });
}

static void watchHost(void) {
    dispatch_queue_t queue = dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0);
    login = dlsym(RTLD_DEFAULT, "reniumLogin");
    NSString *path = [NSHomeDirectory() stringByAppendingPathComponent:@"activity"];
    int fd = open(path.fileSystemRepresentation, O_RDONLY | O_CREAT, 0600);
    if (fd < 0) return;
    flock(fd, LOCK_SH | LOCK_NB); // Keep the next session from sweeping an editor still saving.
#ifdef RENIUM_LAZY_VIEW
    canPause = true;
#else
    // The host stages ReniumHeadless.lua plus all the requested plugins before
    // launch. A plugin's timers must keep running between requests.
    NSString *plugins = [NSHomeDirectory() stringByAppendingPathComponent:@"Documents/Roblox/Plugins"];
    NSArray *files = [NSFileManager.defaultManager contentsOfDirectoryAtPath:plugins error:nil];
    canPause = files.count == 2 && [files containsObject:@"ReniumHeadless.lua"] &&
               [files containsObject:@"ReniumHeadlessPid.lua"];
#endif
    wake = dispatch_semaphore_create(0);
    space = dispatch_queue_create("renium.space", DISPATCH_QUEUE_SERIAL);
    dispatch_source_t changes = dispatch_source_create(DISPATCH_SOURCE_TYPE_VNODE, fd,
                                                       DISPATCH_VNODE_WRITE, queue);
    dispatch_source_set_event_handler(changes, ^{
        static uint8_t asked;
        // The state, what changes when somebody asks for something, and whether a test is to stop.
        uint8_t now[3] = {0, asked + 1, 0}, idle;
        if (pread(fd, now, 3, 0) < 1) return;
        idle = now[0];
#ifdef RENIUM_LAZY_VIEW
        static uint8_t stops;
        if (now[1] != asked) worked();
        if (now[2] && !stops) testStops();
        // Stop finished. The next Solo can start before idle cleanup gets
        // a turn, leaving each old place waiting for unfinished texture packs.
        if (!now[2] && stops) dispatch_async(space, ^{ endPacks(); });
        stops = now[2];
#endif
        asked = now[1];
        if (idle == 2 || idle == saveAndQuit) {
            requested = idle;
            idle = 0;
        }
        if (idle == resting) return;
        if (!idle) dispatch_sync(space, ^{ reniumHoles(false); });
        resting = idle;
        if (!idle) dispatch_semaphore_signal(wake);
        appState(idle ? 1 : 4, true); // Qt::ApplicationHidden, Qt::ApplicationActive
#ifdef RENIUM_LAZY_VIEW
        if (idle) askScripts();
#endif
        rests++;
        if (idle) cleanUp(rests, 1);
#ifdef RENIUM_LAZY_VIEW
        else {
            unsigned now = rests;
            dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC), space, ^{ if (now == rests) returnPages(); });
        }
#endif
    });
    dispatch_resume(changes);
}

// Studio copies the window's backing scale to the layer. With no window that
// is zero, giving a 0 x 0 viewport and an endless cycle of layout changes.
@interface ReniumLayer : CAMetalLayer
@end
extern void reniumDrawable(id<CAMetalDrawable>);
@implementation ReniumLayer
- (id<CAMetalDrawable>)nextDrawable {
    id<CAMetalDrawable> frame = [super nextDrawable];
    if (frame) reniumDrawable(frame);
    return frame;
}
- (void)setContentsScale:(CGFloat)value {
    [super setContentsScale:value > 0 ? value : 1];
}
@end

@interface ReniumView : NSView
@property(nonatomic) BOOL widget;
@end
@implementation ReniumView
- (void)setLayer:(CALayer *)layer {
    // AppKit autoreleases a reference to the view, and Core Animation's pending
    // transaction owns a replaced layer. Offscreen Qt has no Cocoa event loop
    // to end either.
    @autoreleasepool {
        if ([layer isKindOfClass:CAMetalLayer.class]) layer = [ReniumLayer layer];
        [super setLayer:layer];
    }
    [CATransaction flush];
}
@end

// Qt needs its own numeric IDs. Studio expects a Cocoa view at those addresses.
// Give it a detached view, with no NSApplication window or display connection.
NSMutableDictionary *views;
// A destroyed plugin panel no longer owns its Metal layer. A standalone
// QWindow, unlike a QWidget, never appears in QWidget::find.
static void retireViews(void) {
#ifdef RENIUM_LAZY_VIEW
    extern void retireTests(void);
    retireTests();
#endif
    @autoreleasepool {
        NSArray *keys = views.allKeys;
        for (NSNumber *key in keys) {
            ReniumView *view = views[key];
            if (view.widget && !findWidget(key.unsignedLongLongValue)) [views removeObjectForKey:key];
        }
        // Core Animation's pending transaction still owns the retired layers.
        if (views.count != keys.count) [CATransaction flush];
    }
}

// Studio replaces a Metal layer only before it makes the next device. Until then
// each would keep its three frames.
void dropLayers(void) {
    @autoreleasepool {
        for (ReniumView *view in views.allValues)
            if ([view.layer isKindOfClass:CAMetalLayer.class]) view.layer = [CALayer layer];
    }
}

static uintptr_t detached(void *caller, uintptr_t wid) {
    Dl_info info;
    if (!dladdr(caller, &info) || !strstr(info.dli_fname, "/MacOS/ReniumEngine")) return wid;
    if (!views) {
        watchHost();
        views = [NSMutableDictionary new];
    }
    if (!views[@(wid)]) {
        retireViews();
        unsigned w = 800, h = 600;
        sscanf(getenv("RENIUM_SIZE"), "%ux%u", &w, &h);
        ReniumView *view = [[ReniumView alloc] initWithFrame:NSMakeRect(0, 0, w, h)];
        view.widget = findWidget(wid) != NULL;
        views[@(wid)] = view;
        [view release];
    }
    return (uintptr_t)views[@(wid)];
}

extern uintptr_t windowId(const void *) __asm__("__ZNK7QWindow5winIdEv");
static uintptr_t local_widgetId(const void *p) {
    return detached(__builtin_return_address(0), widgetId(p));
}
static uintptr_t local_windowId(const void *p) {
    return detached(__builtin_return_address(0), windowId(p));
}
REPLACE(widgetId);
REPLACE(windowId);

// Qtitan's floating panels read the native view directly from the first
// field of QWidgetData. A Qt offscreen ID is not a Cocoa object.
extern uintptr_t *widgetData(void *) __asm__("__Z15qt_qwidget_dataP7QWidget");
static uintptr_t *local_widgetData(void *widget) {
    Dl_info info;
    static uintptr_t noView;
    if (dladdr(__builtin_return_address(0), &info) && strstr(info.dli_fname, "/libQtitanBase.dylib"))
        return &noView;
    return widgetData(widget);
}
REPLACE(widgetData);
