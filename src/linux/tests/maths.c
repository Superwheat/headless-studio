/* What the C library's maths functions answer, to the last bit: a sum over every 200 of 240,000 answers of each.
 * Run it on Windows and in Wine, then: diff windows.txt wine.txt | grep '^<' | cut -d' ' -f2 | uniq -c
 *   x86_64-w64-mingw32-gcc -O2 -o maths.exe maths.c */
#include <windows.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

enum { BLOCKS = 1200, BLOCK = 200 };
static uint64_t seed;

static uint64_t random_bits(void)
{
    seed ^= seed << 13;
    seed ^= seed >> 7;
    seed ^= seed << 17;
    return seed;
}

/* Small, ordinary and large numbers, and any bits at all. */
static double number(int i)
{
    static const double range[] = {2, 20, 2000, 1e-3, 1e6};
    double x = (random_bits() >> 11) / 9007199254740992.0 - .5;
    if (i % 6 < 5) return x * range[i % 6];
    uint64_t bits = random_bits();
    memcpy(&x, &bits, sizeof(x));
    return x;
}

static const char *const one[] = {"sin", "cos", "tan", "asin", "acos", "atan", "sinh", "cosh", "tanh", "exp", "exp2",
    "expm1", "log", "log10", "log2", "log1p", "cbrt", "erf", "erfc", "sqrt", "floor", "ceil", "round", "trunc", "asinh",
    "acosh", "atanh", "tgamma", "lgamma"};
static const char *const two[] = {"atan2", "pow", "fmod", "remainder", "fmax", "fmin", "nextafter", "_hypot"};

static void sums(HMODULE library, const char *function, int arguments, int single)
{
    char name[32];
    sprintf(name, "%s%s", function, single ? "f" : "");
    FARPROC call = GetProcAddress(library, name);
    if (!call) return;
    seed = 88172645463325252ull;
    for (int block = 0; block < BLOCKS; block++) {
        uint64_t sum = 14695981039346656037ull;
        for (int n = 0; n < BLOCK; n++) {
            int i = block * BLOCK + n;
            double x = number(i), y = arguments == 2 ? number(i / 6) : 0, answer;
            if (single) {
                float f = arguments == 2 ? ((float (*)(float, float))call)(x, y) : ((float (*)(float))call)(x);
                answer = f;
            } else {
                answer = arguments == 2 ? ((double (*)(double, double))call)(x, y) : ((double (*)(double))call)(x);
            }
            uint64_t bits = 1; /* any NaN */
            if (answer == answer) memcpy(&bits, &answer, sizeof(bits));
            sum = (sum ^ bits) * 1099511628211ull;
        }
        printf("%s %d %016llx\n", name, block, (unsigned long long)sum);
    }
}

int main(void)
{
    HMODULE library = LoadLibraryA("ucrtbase.dll");
    for (int single = 0; single < 2; single++) {
        for (int i = 0; i < ARRAYSIZE(one); i++) sums(library, one[i], 1, single);
        for (int i = 0; i < ARRAYSIZE(two); i++) sums(library, two[i], 2, single);
    }
    return 0;
}
