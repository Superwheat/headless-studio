/* The relocated data of a program is shared with other runs of it until it is written (patches 0029 and 0054). Two tables
 * of addresses, one constant and one not, are looked through, and every eighth page of the second is written. Then a
 * second run of the program has to see the first values and the first run its own. Prints how many pages each has for
 * itself; 1 if a value is wrong or more pages are private than were written, with a few to spare for the neighbours.
 *   x86_64-w64-mingw32-gcc -O2 -o relocated.exe relocated.c -lpsapi
 *   wine relocated.exe */
#define _WIN32_WINNT 0x0a00
#include <windows.h>
#include <psapi.h>
#include <stdio.h>
#include <string.h>

#define PAGE 4096
#define COUNT (64 * 1024)   /* 512 KiB, less than the 1 MiB 0029 asks for */
#define PIECE (COUNT / 16)
#define FROM(i) [(i) * PIECE ... (i) * PIECE + PIECE - 1] = marks + (i)
#define ALL FROM(0), FROM(1), FROM(2), FROM(3), FROM(4), FROM(5), FROM(6), FROM(7), \
    FROM(8), FROM(9), FROM(10), FROM(11), FROM(12), FROM(13), FROM(14), FROM(15)

static char marks[16] = "0123456789abcdef";
static char *const constant[COUNT] __attribute__((aligned(PAGE))) = {ALL};
static char *table[COUNT] __attribute__((aligned(PAGE))) = {ALL};
static char empty[300000];

static unsigned private_pages(const void *start, size_t size)
{
    static PSAPI_WORKING_SET_EX_INFORMATION info[COUNT * sizeof(void *) / PAGE];
    unsigned i, n = size / PAGE, own = 0;
    for (i = 0; i < n; i++) info[i].VirtualAddress = (char *)start + i * PAGE;
    if (!QueryWorkingSetEx(GetCurrentProcess(), info, n * sizeof *info)) return ~0u;
    for (i = 0; i < n; i++) own += info[i].VirtualAttributes.Valid && !info[i].VirtualAttributes.Shared;
    return own;
}

static unsigned look(const char *who, int written)
{
    unsigned i, wrong = 0;
    for (i = 0; i < COUNT; i++) {
        volatile char *const *c = (volatile char *const *)constant, *const *t = (volatile char *const *)table;
        wrong += c[i] != marks + i / PIECE || *c[i] != "0123456789abcdef"[i / PIECE];
        wrong += t[i] != (written && i % 4096 == 7 ? (char *)&table[i] : marks + i / PIECE);
    }
    for (i = 0; i < sizeof empty; i++) wrong += ((volatile char *)empty)[i] != 0;
    printf("%s at %p: %u wrong, private pages: %u constant, %u writable\n", who, (void *)GetModuleHandle(0), wrong,
           private_pages(constant, sizeof constant), private_pages(table, sizeof table));
    fflush(stdout);
    return wrong;
}

int main(int argc, char **argv)
{
    char name[MAX_PATH], line[MAX_PATH + 16];
    STARTUPINFOA start = {.cb = sizeof start, .dwFlags = STARTF_USESTDHANDLES};
    PROCESS_INFORMATION child;
    DWORD code = 1;
    unsigned i, wrong;

    if (argc > 1) return look("second", 0) || private_pages(table, sizeof table) > 4;
    wrong = look("first", 0);
    for (i = 7; i < COUNT; i += 4096) table[i] = (char *)&table[i];
    GetModuleFileNameA(0, name, sizeof name);
    snprintf(line, sizeof line, "\"%s\" second", name);
    start.hStdOutput = start.hStdError = GetStdHandle(STD_OUTPUT_HANDLE);
    if (!CreateProcessA(name, line, 0, 0, TRUE, CREATE_NO_WINDOW, 0, 0, &start, &child)) return 1;
    WaitForSingleObject(child.hProcess, INFINITE);
    GetExitCodeProcess(child.hProcess, &code);
    wrong += look("written", 1) + code;
    if (private_pages(constant, sizeof constant) > 4 || private_pages(table, sizeof table) > COUNT / 4096 + 4) wrong++;
    puts(wrong ? "FAIL" : "PASS");
    return wrong != 0;
}
