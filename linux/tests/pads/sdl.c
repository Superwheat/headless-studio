/* The way the engine finds game pads: through SDL 3, which it has built in. Prints what SDL sees for argv[1] seconds.
   x86_64-w64-mingw32-gcc -O2 -o sdl.exe sdl.c -ISDL3/include -LSDL3/lib -lSDL3   (SDL3-devel-*-mingw.tar.gz of libsdl-org/SDL) */
#define SDL_MAIN_HANDLED
#include <SDL3/SDL.h>
#include <stdio.h>
#include <stdlib.h>
int main(int c, char **a)
{
    setvbuf(stdout, 0, _IONBF, 0); Uint64 t = SDL_GetTicks(), end = t + 1000 * (c > 1 ? atoi(a[1]) : 5);
    if (!SDL_Init(SDL_INIT_GAMEPAD)) { printf("no pads: %s\n", SDL_GetError()); return 1; }
    printf("ready after %u ms\n", (unsigned)(SDL_GetTicks() - t));
    for (SDL_Event e; SDL_GetTicks() < end; SDL_Delay(10)) while (SDL_PollEvent(&e))
    {
        unsigned at = SDL_GetTicks() - t;
        if (e.type == SDL_EVENT_GAMEPAD_ADDED) { SDL_Gamepad *g = SDL_OpenGamepad(e.gdevice.which); printf("%5u added: %s %04x:%04x\n", at, SDL_GetGamepadName(g), SDL_GetGamepadVendor(g), SDL_GetGamepadProduct(g)); }
        if (e.type == SDL_EVENT_GAMEPAD_REMOVED) printf("%5u removed\n", at);
        if (e.type == SDL_EVENT_GAMEPAD_BUTTON_DOWN) printf("%5u button %s\n", at, SDL_GetGamepadStringForButton(e.gbutton.button));
        if (e.type == SDL_EVENT_GAMEPAD_AXIS_MOTION && abs(e.gaxis.value) > 9000) printf("%5u axis %s %d\n", at, SDL_GetGamepadStringForAxis(e.gaxis.axis), e.gaxis.value);
    }
    SDL_Quit(); printf("end\n"); return 0;
}
