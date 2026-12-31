#!/bin/bash
# Exercise the prepared launcher's allocator without starting Studio.
set -eu
cd "${1:?usage: footprint.sh PREPARED_FOLDER}"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
lib="$PWD/Studio.app/Contents/MacOS"
# The signed crash handler rejects a library signed by a different team.
team() { codesign -dv "$lib/$1" 2>&1 | sed -n '/^TeamIdentifier=/p'; }
if [[ $(team RobloxCrashHandler) != "$(team libmimalloc.3.dylib)" ]]; then
    echo "The crash handler and its allocator have different signers" >&2
    exit 1
fi
allocator=libmimalloc.3.dylib
bridge=()
if otool -L "$lib/ReniumEngine" | grep -q '@rpath/librenium-mi.dylib'; then
    allocator=librenium-mi.dylib
    bridge=("DYLD_INSERT_LIBRARIES=$PWD/studio.dylib")
fi
clang -Wall -Werror -O2 "$lib/$allocator" -Wl,-rpath,"$lib" -Wl,-rpath,"$lib/../Frameworks" -o "$tmp/check" -x c - <<'C'
#include <assert.h>
#include <dlfcn.h>
#include <errno.h>
#include <libproc.h>
#include <mach/mach.h>
#include <mach/mach_vm.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

void *mi_malloc(size_t), *mi_malloc_aligned(size_t, size_t);
size_t mi_good_size(size_t), mi_usable_size(const void *);
void mi_free(void *);
void mi_collect(_Bool);
void mi_register_deferred_free(void (*)(_Bool, uint64_t, void *), void *);
void *mi_heap_new_ex(int, _Bool, void *), *mi_heap_malloc(void *, size_t);
void mi_heap_delete(void *);

static struct rusage_info_v4 usage(void) {
    struct rusage_info_v4 info;
    assert(proc_pid_rusage(getpid(), RUSAGE_INFO_V4, (rusage_info_t *)&info) == 0);
    return info;
}

// Studio's threads sleep in this wait of the bridge until the value changes.
static int (*sleep_thread)(uint32_t, void *, uint64_t, uint32_t);
int __ulock_wake(uint32_t, void *, uint64_t);
enum { sleepers = 8, classes = 64, each = 40 << 10 };
static void *freed[sleepers][classes][each / 16 + 1];
static _Atomic uint32_t value;
static _Atomic int asleep, woken, done, rounds;
static void (*collect)(void);
static void again(_Bool force, uint64_t heartbeat, void *arg) {
    if (force && ++rounds == 1) collect();
}
static void *sleeper(void *mine) {
    void *(*blocks)[each / 16 + 1] = mine;
    // Answer the requests so far, so that the pages below stay with this thread until the next one.
    assert(sleep_thread(0x1000001, &value, 1, 0) >= 0);
    // Each size leaves a page with room.
    for (int c = 0; c < classes; ++c)
        for (int i = 0, size = 16 * (c + 1); i < each / size; ++i) memset(blocks[c][i] = mi_malloc(size), 1, size);
    ++asleep;
    assert(sleep_thread(0x1000001, &value, 0, 0) >= 0 && value == 1);
    ++woken;
    // macOS may coalesce the collector's sleeps past this thread's deadline.
    const uint32_t timeout = 300000;
    uint64_t start = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
    assert(sleep_thread(0x1000001, &value, 1, timeout) == -ETIMEDOUT);
    assert(clock_gettime_nsec_np(CLOCK_UPTIME_RAW) - start >= timeout * 1000ull);
    ++done;
    return 0;
}

// Threads with heaps of four tags free each other's blocks. With Roblox's own library
// one that looks for a page soon waits for itself.
static void *_Atomic swapped[500];
static _Atomic int swapping = sleepers;
static void *swapper(void *seed) {
    void *heaps[4] = {0};
    unsigned random = (uintptr_t)seed;
    for (int i = 0; i < 400000; ++i) {
        random = random * 1103515245 + 12345;
        int tag = random >> 16 & 3;
        if (!heaps[tag]) heaps[tag] = mi_heap_new_ex(tag, 0, 0);
        mi_free(atomic_exchange(swapped + (random >> 18) % 500, mi_heap_malloc(heaps[tag], 16 + (random >> 8) % 1000)));
        if (i % 64) continue;
        mi_heap_delete(heaps[tag]);
        heaps[tag] = 0;
    }
    --swapping;
    return 0;
}

// Like Studio, writes a sound to a file of its own. Returns which file that really is.
static ino_t sound(const char *name, int kind) {
    static unsigned char bytes[300000];
    for (size_t i = 0; i < sizeof bytes; ++i) bytes[i] = i * kind;
    char path[1024];
    snprintf(path, sizeof path, "%sRoblox/sounds/%s", getenv("TMPDIR"), name);
    FILE *file = fopen(path, "wb");
    assert(file && fwrite(bytes, 1, sizeof bytes, file) == sizeof bytes && !fclose(file));
    static unsigned char back[sizeof bytes + 1];
    assert((file = fopen(path, "rb")) && fread(back, 1, sizeof back, file) == sizeof bytes && !fclose(file));
    assert(!memcmp(back, bytes, sizeof bytes));
    struct stat info;
    assert(!stat(path, &info));
    return info.st_ino;
}

static unsigned backing(void *p) {
    mach_vm_address_t at = (uintptr_t)p;
    mach_vm_size_t size;
    unsigned depth = 1;
    vm_region_submap_info_data_64_t info;
    mach_msg_type_number_t n = VM_REGION_SUBMAP_INFO_COUNT_64;
    assert(mach_vm_region_recurse(mach_task_self(), &at, &size, &depth,
                                  (vm_region_recurse_info_t)&info, &n) == KERN_SUCCESS);
    assert(size <= 64 * 1024); // Reuse used to join eight slices back together.
    return info.object_id;
}

int main(int argc, char **argv) {
    if (argc > 1) {
        // A separate player can reuse the editor's sound.
        struct stat info;
        assert(!chdir(getenv("TMPDIR")) && !stat("Roblox/sounds/RBX3", &info));
        if (sound("RBX10", 3) != info.st_ino) {
            fputs("Player wrote the editor's sound again\n", stderr);
            return 1;
        }
        return 0;
    }
    // The second pass reuses the ranges released by the first.
    enum { count = 1792, bytes = 12 * 1024 };
    void *blocks[count];
    for (int pass = 1; pass <= 2; ++pass) {
        struct rusage_info_v4 start = usage();
        for (int i = 0; i < count; ++i) {
            blocks[i] = mi_malloc(bytes);
            memset(blocks[i], 1, bytes);
        }
        struct rusage_info_v4 live = usage();
        // RSS falls even when a single VM object keeps every unmapped page in RAM.
        if (getenv("DYLD_INSERT_LIBRARIES")) assert(backing(blocks[0]) != backing(blocks[count - 1]));
        for (int i = 0; i < count; ++i) mi_free(blocks[i]);
        mi_collect(1);
        struct rusage_info_v4 end = usage();
        printf("Pass %d, KiB before %llu, written %llu, released %llu\n", pass,
               start.ri_phys_footprint >> 10, live.ri_phys_footprint >> 10, end.ri_phys_footprint >> 10);
        if (live.ri_phys_footprint < start.ri_phys_footprint + count * bytes) return 1;
        // Pages merely marked reusable can leave the entire batch resident.
        if (getenv("DYLD_INSERT_LIBRARIES") && end.ri_resident_size >= start.ri_resident_size + count * bytes) {
            fputs("The entire batch is still resident after collection\n", stderr);
            return 1;
        }
    }
    // At rest the bridge returns the pages between lasting blocks and leaves those alone.
    void (*holes)(_Bool) = dlsym(RTLD_DEFAULT, "reniumHoles");
    if (!holes) return 0;
    for (size_t size = 2048; size <= 16384; size *= 2) {
        void *p = mi_malloc_aligned(size, size);
        assert((uintptr_t)p % size == 0 && mi_usable_size(p) == size);
        mi_free(p);
    }
    // Both the first allocation and the direct lookup on reuse must fit.
    for (size_t n = 385; n <= 768; ++n) {
        size_t bytes = n <= 464 ? 464 : n <= 512 ? 512 : n <= 656 ? 656 : 768;
        void *p = mi_malloc(n);
        assert(mi_good_size(n) == bytes && mi_usable_size(p) == bytes);
        mi_free(p);
    }
    // The same sound is on the disk once, for as long as one of its files is there.
    assert(!chdir(getenv("TMPDIR")) && !mkdir("Roblox", 0700) && !mkdir("Roblox/sounds", 0700));
    ino_t first = sound("RBX1", 1);
    assert(sound("RBX2", 1) == first && sound("RBX3", 3) != first && sound("other", 1) != first);
    assert(!unlink("Roblox/sounds/RBX1") && sound("RBX4", 1) == sound("RBX5", 1));
    assert(!unlink("Roblox/sounds/RBX2") && !unlink("Roblox/sounds/RBX4") && !unlink("Roblox/sounds/RBX5"));
    assert(sound("RBX6", 1) && sound("RBX7", 1) == sound("RBX8", 1));
    // Studio reuses a filename for another sound of the same length.
    assert(!unlink("Roblox/sounds/RBX6") && sound("RBX6", 6));
    sound("RBX9", 1);
    puts("Sounds are written once");
    // A large clear empties exactly its bytes and gives their pages back.
    enum { large = 16 << 20, before = 12345, after = 6789 };
    unsigned char *block = mi_malloc(large);
    for (int pass = 1; pass <= 2; ++pass) {
        memset(block, 1, large);
        struct rusage_info_v4 full = usage();
        bzero(block + before, large - before - after);
        struct rusage_info_v4 clear = usage();
        printf("Clear %d, KiB before %llu, cleared %llu\n", pass, full.ri_phys_footprint >> 10, clear.ri_phys_footprint >> 10);
        assert(clear.ri_phys_footprint + (15 << 20) < full.ri_phys_footprint);
        for (int i = 0; i < large; ++i) assert(block[i] == (i < before || i >= large - after));
    }
    mi_free(block);
    // Elsewhere it leaves pages alone that were never written, and empties the others.
    static unsigned char table[large];
    unsigned char *places[] = {table, mmap(0, large, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON, -1, 0)};
    for (int i = 0; i < 2; ++i) for (int pass = 1; pass <= 2; ++pass) {
        block = places[i];
        struct rusage_info_v4 empty = usage();
        bzero(block + before, large - before - after);
        struct rusage_info_v4 clear = usage();
        printf("Untouched %d, KiB before %llu, cleared %llu\n", pass, empty.ri_phys_footprint >> 10, clear.ri_phys_footprint >> 10);
        assert(clear.ri_phys_footprint < empty.ri_phys_footprint + (1 << 20));
        for (int k = 0; k < large; k += 100000) memset(block + k, 1, 20000);
        memset(block, 1, before);
        memset(block + large - after, 1, after);
        bzero(block + before, large - before - after);
        for (int k = 0; k < large; ++k) assert(block[k] == (k < before || k >= large - after));
        if (pass == 1) assert(madvise(block, large, MADV_FREE_REUSABLE) == 0);
        bzero(block, large);
        for (int k = 0; k < large; ++k) assert(!block[k]);
    }
    enum { mixed = 4000 };
    static unsigned char *lasting[mixed];
    static size_t sizes[mixed];
    for (int pass = 1; pass <= 2; ++pass) {
        for (int i = 0; i < mixed; ++i) if (!lasting[i]) {
            sizes[i] = 8192 + i * 7919u % 57344;
            lasting[i] = mi_malloc(sizes[i]);
            memset(lasting[i], i % 251, sizes[i]);
        }
        for (int i = 0; i < mixed; ++i) if (i % 5) {
            mi_free(lasting[i]);
            lasting[i] = 0;
        }
        mi_collect(1);
        struct rusage_info_v4 full = usage();
        holes(1);
        struct rusage_info_v4 rest = usage();
        for (int i = 0; i < mixed; i += 5)
            for (size_t k = 0; k < sizes[i]; ++k) assert(lasting[i][k] == i % 251);
        printf("Holes %d, KiB before %llu, at rest %llu\n", pass, full.ri_phys_footprint >> 10, rest.ri_phys_footprint >> 10);
        assert(rest.ri_phys_footprint + (16 << 20) < full.ri_phys_footprint);
        holes(0);
    }
    // A sleeping thread gives back what others freed, and nothing but a new value
    // or the end of its time ends the wait.
    collect = dlsym(RTLD_DEFAULT, "askToCollect");
    sleep_thread = dlsym(RTLD_DEFAULT, "sleepThread");
    assert(collect && sleep_thread);
    value = 0; // macOS refuses to wait on a page that is not there yet.
    // Request a second collection inside the first. A mismatched value makes the wait immediate.
    mi_register_deferred_free(again, 0);
    collect();
    assert(sleep_thread(0x1000001, &value, 1, 0) >= 0);
    mi_register_deferred_free(0, 0);
    if (rounds != 2) {
        fputs("Missed the collection requested during the first one\n", stderr);
        return 1;
    }
    for (int i = 0; i < sleepers; ++i) {
        pthread_t thread;
        assert(pthread_create(&thread, 0, sleeper, freed[i]) == 0);
    }
    while (asleep != sleepers) usleep(1000);
    // The first block of each size stays and keeps its page.
    for (size_t i = 0; i < sizeof freed / sizeof(void *); ++i)
        if (i % (each / 16 + 1)) mi_free(freed[0][0][i]);
    usleep(50000);
    struct rusage_info_v4 full = usage();
    collect();
    usleep(50000);
    struct rusage_info_v4 rest = usage();
    printf("Sleepers, KiB before %llu, collected %llu\n", full.ri_phys_footprint >> 10, rest.ri_phys_footprint >> 10);
    assert(rest.ri_phys_footprint + (1 << 20) < full.ri_phys_footprint && !woken);
    // Another thread can now fill those pages.
    int shared = 0;
    for (int c = 0; c < classes; ++c) {
        uintptr_t block = (uintptr_t)mi_malloc(16 * (c + 1));
        int i = 0; // Neighbouring sizes share a page.
        while (i < sleepers * classes && block >> 16 != (uintptr_t)freed[0][i][0] >> 16) ++i;
        shared += i < sleepers * classes;
    }
    printf("%d of %d blocks lie on a sleeper's page\n", shared, classes);
    assert(shared > classes / 2);
    value = 1;
    __ulock_wake(0x1000101, &value, 0);
    while (woken != sleepers) usleep(1000);
    // Rounds right after each other also reach threads that have just gone back to sleep.
    while (done != sleepers) {
        collect();
        collect();
        usleep(1000);
    }
    for (uintptr_t i = 0; i < sleepers; ++i) {
        pthread_t thread;
        assert(pthread_create(&thread, 0, swapper, (void *)i) == 0);
    }
    for (int i = 0; swapping; ++i) {
        if (i == 20000) {
            fputs("A thread that looks for a page waits for itself\n", stderr);
            return 1;
        }
        usleep(1000);
    }
    puts("Tagged heaps swapped their blocks");
}
C
env -i HOME="$tmp" CFFIXED_USER_HOME="$tmp" RENIUM_EDIT_HOME="$tmp" TMPDIR="$tmp/" ${bridge[@]+"${bridge[@]}"} \
    $(grep -oE 'MIMALLOC_[A-Z_]+=-?[0-9]+' studio) "$tmp/check"
if (( ${#bridge[@]} )); then
    env -i HOME="$tmp/Roblox" RENIUM_EDIT_HOME="$tmp" TMPDIR="$tmp/" "${bridge[@]}" "$tmp/check" player
fi
