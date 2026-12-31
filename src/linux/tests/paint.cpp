// paint.exe : wake-ups in a second while a window that can never be painted waits for painting, and whether ordinary painting still comes
#include <windows.h>
#include <stdio.h>
static int painted; static LRESULT CALLBACK proc(HWND w, UINT m, WPARAM a, LPARAM b) { if (m == WM_PAINT) { PAINTSTRUCT p; BeginPaint(w, &p); EndPaint(w, &p); painted++; return 0; } return DefWindowProcA(w, m, a, b); }
static int run(int ms) { int n = 0; MSG m; DWORD end = GetTickCount() + ms; for (DWORD t; (t = GetTickCount()) < end;) { if (MsgWaitForMultipleObjectsEx(0, 0, end - t, QS_ALLINPUT, MWMO_INPUTAVAILABLE) == WAIT_TIMEOUT) break; n++; while (PeekMessageA(&m, 0, 0, 0, PM_REMOVE)) DispatchMessageA(&m); } return n; }
static void check(const char *what, bool ok) { printf("%s: %s\n", what, ok ? "right" : "WRONG"); }
int main() {
  WNDCLASSA c{}; c.lpfnWndProc = proc; c.lpszClassName = "t"; RegisterClassA(&c); run(200);
  HWND q = CreateWindowA("t", "", WS_POPUP | WS_VISIBLE, 0, 0, 90, 90, HWND_MESSAGE, 0, 0, 0); InvalidateRect(q, 0, 1); painted = 0;
  int n = run(1000); printf("message-only window: %d wake-ups in a second, painted %d\n", n, painted);
  HWND w = CreateWindowA("t", "", WS_POPUP | WS_VISIBLE, 10, 10, 90, 90, 0, 0, 0, 0); painted = 0; run(300); check("a shown window is painted", painted > 0);
  painted = 0; InvalidateRect(w, 0, 1); run(300); check("again after an invalidation", painted == 1);
  ShowWindow(w, SW_HIDE); run(100); InvalidateRect(w, 0, 1); painted = 0; n = run(1000); check("a hidden window is not", painted == 0); printf("hidden window: %d wake-ups in a second\n", n);
  painted = 0; ShowWindow(w, SW_SHOW); run(300); check("shown again it is", painted > 0);
  HWND k = CreateWindowA("t", "", WS_CHILD | WS_VISIBLE, 5, 5, 40, 40, w, 0, 0, 0); run(200); InvalidateRect(k, 0, 1); ShowWindow(w, SW_HIDE); run(100); painted = 0; ShowWindow(w, SW_SHOW); run(300); check("a child whose parent was hidden is", painted >= 2);
  HWND s = CreateWindowA("t", "", WS_POPUP, 10, 10, 90, 90, HWND_MESSAGE, 0, 0, 0); ShowWindow(s, SW_SHOW); InvalidateRect(s, 0, 1); run(100); SetParent(s, 0); ShowWindow(s, SW_SHOW); painted = 0; InvalidateRect(s, 0, 1); run(300); check("a message-only window brought to the desktop is", painted > 0);
  run(200); painted = 0; RedrawWindow(w, 0, 0, RDW_INTERNALPAINT | RDW_NOCHILDREN); n = run(1000); check("a paint request without an area is answered once", painted == 1); printf("painted %d\n", painted); printf("after it: %d wake-ups in a second\n", n);
  HWND r = CreateWindowA("t", "", WS_POPUP | WS_VISIBLE, 10, 10, 90, 90, 0, 0, 0, 0); HWND rk = CreateWindowA("t", "", WS_CHILD | WS_VISIBLE, 5, 5, 40, 40, r, 0, 0, 0); run(200); InvalidateRect(r, 0, 1); InvalidateRect(rk, 0, 1); SetParent(r, HWND_MESSAGE); painted = 0; n = run(1000); printf("moved away with something to paint: %d wake-ups in a second, painted %d\n", n, painted); DestroyWindow(r); n = run(500); printf("destroyed: %d\n", n);
  HWND i = CreateWindowA("t", "", WS_POPUP | WS_VISIBLE, 10, 10, 90, 90, 0, 0, 0, 0); HWND ik = CreateWindowA("t", "", WS_CHILD | WS_VISIBLE, 5, 5, 40, 40, i, 0, 0, 0); run(200); InvalidateRect(ik, 0, 1); ShowWindow(i, SW_MINIMIZE); painted = 0; n = run(1000); printf("child of a minimized window: %d wake-ups in a second, painted %d\n", n, painted); painted = 0; ShowWindow(i, SW_RESTORE); run(300); check("restored it is painted", painted >= 2); DestroyWindow(i); run(100);
  MSG m; InvalidateRect(w, 0, 0); painted = 0; PeekMessageA(&m, q, 0, 0, PM_REMOVE); PeekMessageA(&m, 0, WM_TIMER, WM_TIMER, PM_REMOVE); run(300); check("a search for one window or message takes no painting away", painted > 0); }
