// Where Windows enters our libraries. When the process ends it has stopped all other threads wherever they were, and the
// clean-up of the C++ runtime, or a swap chain released there, would wait forever for what they held.
#include <windows.h>
extern "C" BOOL WINAPI DllMainCRTStartup(HANDLE, DWORD, LPVOID);
extern "C" BOOL WINAPI enter(HANDLE module, DWORD why, LPVOID ending) {
    return (why == DLL_PROCESS_DETACH && ending) || DllMainCRTStartup(module, why, ending);
}
