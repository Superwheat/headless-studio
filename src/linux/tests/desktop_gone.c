/* A window can still be made inside the hidden one of the desktop when the desktop's process is gone and a thread that
   answers nothing has got its number. Prints "fine" or "stands still".
   x86_64-w64-mingw32-gcc -O2 -static -o desktop_gone.exe desktop_gone.c */
#include <windows.h>
#include <stdio.h>

static DWORD WINAPI silent( void *arg ) { MSG msg; PeekMessageA( &msg, 0, 0, 0, PM_NOREMOVE ); SetEvent( arg ); Sleep( INFINITE ); return 0; }

static DWORD WINAPI make( void *arg ) { *(HWND *)arg = CreateWindowA( "STATIC", "", WS_CHILD | WS_VISIBLE, 0, 0, 10, 10, HWND_MESSAGE, 0, 0, 0 ); return 0; }

int main(void)
{
    HWND desktop = GetDesktopWindow(), made = 0; DWORD pid, owner = GetWindowThreadProcessId( desktop, &pid ), tid = 0; HANDLE event = CreateEventA( 0, 0, 0, 0 ), process = OpenProcess( PROCESS_TERMINATE | SYNCHRONIZE, 0, pid ), thread;
    int tries;

    if (!TerminateProcess( process, 0 ) || WaitForSingleObject( process, 5000 )) { printf( "the desktop's process %04lx does not end: %lu\n", pid, GetLastError() ); return 2; }
    CloseHandle( process );
    printf( "the desktop's thread was %04lx, now it is said to be %04lx\n", owner, GetWindowThreadProcessId( desktop, 0 ) );
    for (tries = 0; tries < 5000; tries++)
    {
        thread = CreateThread( 0, 0, silent, event, CREATE_SUSPENDED, &tid );
        if (tid == owner) break;
        TerminateThread( thread, 0 ); CloseHandle( thread );
    }
    if (tid != owner) { printf( "no thread got that number in %d tries\n", tries ); return 2; }
    ResumeThread( thread ); WaitForSingleObject( event, 5000 ); printf( "thread %d got that number\n", tries + 1 );
    thread = CreateThread( 0, 0, make, &made, 0, 0 );
    if (WaitForSingleObject( thread, 5000 )) { printf( "stands still\n" ); fflush( stdout ); ExitProcess( 1 ); }
    printf( made ? "fine\n" : "no window: %lu\n", GetLastError() ); return !made;
}
