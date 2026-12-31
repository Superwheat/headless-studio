/* pads.exe DLL   prints every change of the four pads until the file "end" is there; what the engine asks: state, and once per new pad its capabilities */
#include <windows.h>
#include <xinput.h>
#include <stdio.h>
int main(int c, char **v)
{
    HMODULE m = LoadLibraryA(v[1]); DWORD (WINAPI *state)(DWORD, XINPUT_STATE *) = (void *)GetProcAddress(m, "XInputGetState"), (WINAPI *set)(DWORD, XINPUT_VIBRATION *) = (void *)GetProcAddress(m, "XInputSetState"), (WINAPI *caps)(DWORD, DWORD, XINPUT_CAPABILITIES *) = (void *)GetProcAddress(m, "XInputGetCapabilities");
    DWORD last[4] = {0}, n = 0; BOOL there[4] = {0}; LARGE_INTEGER a, b, f; double worst = 0, sum = 0; QueryPerformanceFrequency(&f); printf("%s %p, bad index %lu\n", v[1], m, state(4, &(XINPUT_STATE){0})); fflush(stdout);
    for (; GetFileAttributesA("end") == INVALID_FILE_ATTRIBUTES; Sleep(10)) for (int i = 0; i < 4; i++)
    {
        XINPUT_STATE s; XINPUT_CAPABILITIES k; QueryPerformanceCounter(&a); DWORD r = state(i, &s); QueryPerformanceCounter(&b); double t = (b.QuadPart - a.QuadPart) * 1e6 / f.QuadPart; sum += t; n++; if (n > 8 && t > worst) worst = t;
        if (!r != there[i]) { there[i] = !r; if (r) printf("%d gone (%lu)\n", i, r); else { r = caps(i, 0, &k); printf("%d is there: caps %lu type %d sub %d flags %x buttons %x motors %x %x\n", i, r, k.Type, k.SubType, k.Flags, k.Gamepad.wButtons, k.Vibration.wLeftMotorSpeed, k.Vibration.wRightMotorSpeed); XINPUT_VIBRATION on = {0x8000, 0x4000}, off = {0}; printf("  shake %lu", set(i, &on)); printf(" still %lu\n", set(i, &off)); } last[i] = 0; r = !there[i]; }
        if (!r && s.dwPacketNumber != last[i]) { last[i] = s.dwPacketNumber; printf("%d #%lu buttons %04x triggers %d %d left %d %d right %d %d\n", i, s.dwPacketNumber, s.Gamepad.wButtons, s.Gamepad.bLeftTrigger, s.Gamepad.bRightTrigger, s.Gamepad.sThumbLX, s.Gamepad.sThumbLY, s.Gamepad.sThumbRX, s.Gamepad.sThumbRY); }
        fflush(stdout);
    }
    printf("%lu questions, %.1f us each, worst %.0f us\n", n, sum / n, worst); return 0;
}
