/* What AMD's win-libm finds in the rest of Microsoft's C library. */
#include <math.h>
#include <stdint.h>
#include <string.h>
#include <xmmintrin.h>

double math_error(int type, const char *name, double a, double b, double result);

double _handle_error(char *name, int op, unsigned long long bits, int type, int flags, int error, double a, double b, int count)
{
    double result;
    memcpy(&result, &bits, sizeof(result));
    return math_error(type, name, a, b, result);
}

float _handle_errorf(char *name, int op, unsigned long long bits, int type, int flags, int error, float a, float b, int count)
{
    float result;
    memcpy(&result, &bits, sizeof(result));
    return math_error(type, name, a, b, result);
}

/* AMD_F_OVERFLOW 1, UNDERFLOW 2, DIVBYZERO 4, INVALID 8, INEXACT 16, as the processor has them. */
void _set_statfp(uintptr_t flags)
{
    _mm_setcsr(_mm_getcsr() | (flags & 3) << 3 | (flags & 4) | (flags >> 3 & 1) | (flags & 16) << 1);
}

/* Windows takes the path with fused multiply-add where the processor has it. This is
 * KUSER_SHARED_DATA.ProcessorFeatures[PF_AVX2_INSTRUCTIONS_AVAILABLE], as in maths.py. */
#define FMA (*(const volatile unsigned char *)0x7ffe029c)
#define ONE(type, name) type name##_fma(type), name##_sse(type); type name(type x) { return FMA ? name##_fma(x) : name##_sse(x); }
#define TWO(type, name) type name##_fma(type, type), name##_sse(type, type); type name(type y, type x) { return FMA ? name##_fma(y, x) : name##_sse(y, x); }
ONE(double, acos) ONE(double, asin) ONE(double, atan) ONE(double, cosh) ONE(double, sinh) ONE(double, tanh) TWO(double, atan2)
ONE(float, acosf) ONE(float, asinf) ONE(float, atanf) ONE(float, coshf) ONE(float, sinhf) ONE(float, tanhf) TWO(float, atan2f)

float _hypotf(float x, float y)
{
    if (isinf(x) || isinf(y)) return INFINITY;
    return sqrt((double)x * x + (double)y * y);
}
