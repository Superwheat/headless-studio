// dcomp.dll for Renium under Wine, which has neither DirectComposition nor IDWriteFontSet::GetMatchingFonts(family, ...).
// Only what renium-shell uses: a visual's swap chain becomes a child window, its clip rectangles that window's region.
// Part of the Linux package (docs/linux.md), and of the live runs on the rented machine, which build it with -DRENIUM_TEST_KEYS.
#define INITGUID
#define NOMINMAX
#include <windows.h>
#include <d2d1.h>
#include <d3d11.h>
#include <dxgi1_2.h>
#include <dwrite_3.h>
#include <stdio.h>
#include <algorithm>
#include <cmath>
#include <map>
#include <vector>
typedef void *P;
void letters(IDWriteFactory3 *);  // letters.cpp
static HRESULT WINAPI todo(P) { fprintf(stderr, "dcomp shim: call not covered\n"); return E_NOTIMPL; }

struct Chain { IDXGISwapChain1 *chain; HWND wnd, parent; RECT at; std::vector<RECT> clips; bool shown; float opacity = 1; ID3D11Texture2D *bright = 0; };
static std::map<P, Chain> chains;       // by swap chain; an entry goes when only this map holds the chain
static HWND lastTarget;
struct Obj {
    P *vt; LONG ref = 1; HWND hwnd = 0; float m[3][2] = {{1, 0}, {0, 1}, {0, 0}}; float opacity = 1;
    D2D1_RECT_F clip{}; bool clipped = false; P content = 0; Obj *transform = 0, *effect = 0, *root = 0; std::vector<Obj *> kids;
};
static std::vector<Obj *> targets;
static void hold(Obj *&slot, Obj *o);
static ULONG WINAPI addref(Obj *o) { return InterlockedIncrement(&o->ref); }
static ULONG WINAPI release(Obj *o) {
    LONG n = InterlockedDecrement(&o->ref);
    if (!n) {
        targets.erase(std::remove(targets.begin(), targets.end(), o), targets.end());
        // Its window may close now, and a picture taken out of it goes on in another: a floating panel that is docked again.
        if (o->hwnd) for (auto &c : chains) if (c.second.parent == o->hwnd && !c.second.shown) SetParent(c.second.wnd, c.second.parent = HWND_MESSAGE);
        hold(o->transform, 0); hold(o->effect, 0); hold(o->root, 0);
        for (Obj *k : o->kids) release(k);
        delete o;
    }
    return n;
}
static void hold(Obj *&slot, Obj *o) { if (o) addref(o); if (slot) release(slot); slot = o; }
static HRESULT WINAPI query(Obj *o, REFIID, P *out) { addref(o); *out = o; return S_OK; }
static P *table(std::initializer_list<std::pair<int, P>> set) {
    P *t = new P[40]; std::fill(t, t + 40, (P)todo); t[0] = (P)query; t[1] = (P)addref; t[2] = (P)release;
    for (auto &s : set) t[s.first] = s.second;
    return t;
}

// Wine copies a window with another inside, and the one inside, to the screen when Present returns. The driver hands the picture over
// on a thread of its own, so the copy often takes the one before; the app draws only when something changes, and nothing would put
// that right. So the last picture is shown again: soon, and later for a slow card.
typedef HRESULT(WINAPI *Show)(IDXGISwapChain1 *, UINT, UINT); static Show show;
struct Late { IDXGISwapChain1 *chain; int shown; };
static std::map<HWND, Late> late;       // the windows whose last picture is to be shown again
static const UINT_PTR LATE = 0x5e41; static const UINT after[] = {16, 50, 250, 1000};
static void settled(HWND h) { auto i = late.find(h); if (i != late.end()) { KillTimer(h, LATE); i->second.chain->Release(); late.erase(i); } }
static void CALLBACK again(HWND h, UINT, UINT_PTR, DWORD) {
    auto i = late.find(h); if (i == late.end()) return;
    IDXGISwapChain1 *c = i->second.chain; DXGI_SWAP_CHAIN_DESC1 d; ID3D11Texture2D *to, *from;
    if (SUCCEEDED(c->GetDesc1(&d)) && d.BufferCount > 1 && SUCCEEDED(c->GetBuffer(0, IID_PPV_ARGS(&to)))) {  // what is on show is the last buffer now
        if (SUCCEEDED(c->GetBuffer(d.BufferCount - 1, IID_PPV_ARGS(&from)))) {
            ID3D11Device *device; ID3D11DeviceContext *context; to->GetDevice(&device); device->GetImmediateContext(&context);
            context->CopyResource(to, from); context->Release(); device->Release(); from->Release();
        }
        to->Release();
    }
    if (FAILED(show(c, 0, 0)) || ++i->second.shown == ARRAYSIZE(after)) settled(h); else SetTimer(h, LATE, after[i->second.shown], again);
}
// A child window cannot let through what is behind it, so a picture with less opacity is darkened, as over black: the app dims all around it.
// The bright one is kept, because the opacity changes while the engine rests, too.
static void shade(Chain &c, bool drawn) {
    if (c.opacity == 1 && !c.bright) return;
    ID3D11Texture2D *to; ID3D11Device *device; ID3D11DeviceContext *context; D3D11_TEXTURE2D_DESC d; D3D11_MAPPED_SUBRESOURCE m;
    if (FAILED(c.chain->GetBuffer(0, IID_PPV_ARGS(&to)))) return;
    to->GetDevice(&device); device->GetImmediateContext(&context);
    if (!c.bright) {
        to->GetDesc(&d); d.Usage = D3D11_USAGE_STAGING; d.CPUAccessFlags = D3D11_CPU_ACCESS_READ; d.BindFlags = d.MiscFlags = 0;
        drawn = SUCCEEDED(device->CreateTexture2D(&d, 0, &c.bright));
    }
    if (c.bright && drawn) context->CopyResource(c.bright, to);
    if (c.bright && SUCCEEDED(context->Map(c.bright, 0, D3D11_MAP_READ, 0, &m))) {
        c.bright->GetDesc(&d); std::vector<BYTE> dark((size_t)m.RowPitch * d.Height); const BYTE *from = (const BYTE *)m.pData; unsigned part = lroundf(c.opacity * 256);
        for (size_t i = 0; i < dark.size(); i++) dark[i] = from[i] * part >> 8;
        context->Unmap(c.bright, 0); context->UpdateSubresource(to, 0, 0, dark.data(), m.RowPitch, 0);
    }
    if (c.opacity == 1) c.bright->Release(), c.bright = 0;
    context->Release(); device->Release(); to->Release();
}
static bool kept;                       // commit shows a picture once more
static HRESULT WINAPI present(IDXGISwapChain1 *c, UINT sync, UINT flags) {
    static const bool mac = GetModuleHandleW(L"winemetal.dll");  // macOS puts windows together itself, and DXMT has one buffer only
    auto i = chains.find(c); if (!kept && i != chains.end()) shade(i->second, true);
    HRESULT hr = show(c, sync, flags); HWND h;
    static const bool all = GetEnvironmentVariableW(L"WAYLAND_DISPLAY", 0, 0) || GetEnvironmentVariableW(L"GAMESCOPE_WAYLAND_DISPLAY", 0, 0);  // there it copies every window (patches/wine/0015)
    if (mac || hr != S_OK || flags || FAILED(c->GetHwnd(&h)) || GetWindowThreadProcessId(h, 0) != GetCurrentThreadId() || !(all || GetWindow(h, GW_CHILD) || GetWindowLongPtrW(h, GWL_STYLE) & WS_CHILD)) return hr;
    Late &l = late[h]; if (l.chain != c) { c->AddRef(); if (l.chain) l.chain->Release(); l.chain = c; }
    l.shown = 0; SetTimer(h, LATE, after[0], again); return hr;
}

// A resize must keep the one buffer: with a second one, commit's Present would show that, which is empty.
typedef HRESULT(WINAPI *Resize)(IDXGISwapChain1 *, UINT, UINT, UINT, DXGI_FORMAT, UINT); static Resize resize;
static HRESULT WINAPI resizeBuffers(IDXGISwapChain1 *c, UINT count, UINT w, UINT h, DXGI_FORMAT format, UINT flags) {
    HWND own; if (SUCCEEDED(c->GetHwnd(&own))) settled(own);
    auto i = chains.find(c); if (i == chains.end()) return resize(c, count, w, h, format, flags);
    if (i->second.bright) i->second.bright->Release(), i->second.bright = 0;
    return resize(c, 1, w, h, format, flags);
}
static LRESULT CALLBACK proc(HWND h, UINT m, WPARAM w, LPARAM l) {
    if (m == WM_NCHITTEST) return HTTRANSPARENT;
    if (m == WM_ERASEBKGND) return 1;
    return DefWindowProcW(h, m, w, l);
}
typedef HRESULT(WINAPI *ForHwnd)(P, IUnknown *, HWND, const DXGI_SWAP_CHAIN_DESC1 *, P, P, IDXGISwapChain1 **);
void patch(P object, int slot, P with);
static HRESULT WINAPI forComposition(P factory, IUnknown *device, const DXGI_SWAP_CHAIN_DESC1 *d, P, IDXGISwapChain1 **out) {
    static ATOM cls = [] { WNDCLASSW c{}; c.lpfnWndProc = proc; c.hInstance = GetModuleHandleW(0); c.lpszClassName = L"ReniumWineLayer"; return RegisterClassW(&c); }();
    if (!IsWindow(lastTarget)) for (Obj *t : targets) if (IsWindow(t->hwnd)) lastTarget = t->hwnd;  // a floating panel that was closed
    HWND w = CreateWindowExW(WS_EX_NOPARENTNOTIFY, (LPCWSTR)(ULONG_PTR)cls, L"", WS_CHILD | WS_DISABLED | WS_CLIPSIBLINGS, 0, 0, d->Width, d->Height, lastTarget, 0, GetModuleHandleW(0), 0);
    DXGI_SWAP_CHAIN_DESC1 n = *d; n.SwapEffect = DXGI_SWAP_EFFECT_SEQUENTIAL; n.BufferCount = 1;  // the picture stays, so it can be shown again after a move
    HRESULT hr = ((ForHwnd)(*(P **)factory)[15])(factory, device, w, &n, 0, 0, out);
    if (FAILED(hr)) { fprintf(stderr, "dcomp shim: swap chain %lx\n", hr); DestroyWindow(w); return hr; }
    P *t = *(P **)*out; if (t[13] != (P)resizeBuffers) {
        resize = (Resize)t[13]; show = (Show)t[8]; patch(*out, 13, (P)resizeBuffers); patch(*out, 8, (P)present);
    }
    (*out)->AddRef(); chains[*out] = Chain{*out, w, lastTarget, {0, 0, (LONG)d->Width, (LONG)d->Height}, {}, false};
    return hr;
}

struct Want { HWND parent; RECT at; std::vector<RECT> clips; float opacity; };
static void walk(Obj *v, HWND parent, std::map<P, Want> &want, float opacity = 1) {
    if (v->effect) opacity *= v->effect->opacity;
    if (v->content && chains.count(v->content)) {
        DXGI_SWAP_CHAIN_DESC1 d; ((IDXGISwapChain1 *)v->content)->GetDesc1(&d);
        float id[3][2] = {{1, 0}, {0, 1}, {0, 0}}; auto &m = v->transform ? v->transform->m : id;
        long x = lroundf(m[2][0]), y = lroundf(m[2][1]), w = lroundf(d.Width * m[0][0]), h = lroundf(d.Height * m[1][1]);
        Want &t = want[v->content]; t.parent = parent; t.opacity = opacity; t.at = RECT{x, y, x + std::max(w, 1L), y + std::max(h, 1L)};
        t.clips.push_back(v->clipped ? RECT{lroundf(v->clip.left * m[0][0]), lroundf(v->clip.top * m[1][1]), lroundf(v->clip.right * m[0][0]), lroundf(v->clip.bottom * m[1][1])} : RECT{0, 0, w, h});
    }
    for (Obj *k : v->kids) walk(k, parent, want, opacity);
}
// The line the app draws around a window that has no edge of its own (gpui's draw_roots) stays free.
static void edged(Want &w) {
    LONG style = GetWindowLongW(w.parent, GWL_STYLE); if (!(style & WS_SYSMENU) || style & WS_MAXIMIZE) return;
    int line = std::max(1u, GetDpiForWindow(w.parent) / 96); RECT all; GetClientRect(w.parent, &all); InflateRect(&all, -line, -line); OffsetRect(&all, -w.at.left, -w.at.top);
    for (RECT &r : w.clips) IntersectRect(&r, &r, &all);
}
static HRESULT WINAPI commit(Obj *) {
    std::map<P, Want> want;
    for (Obj *t : targets) if (t->root) walk(t->root, t->hwnd, want);
    for (auto &w : want) edged(w.second);
    for (auto i = chains.begin(); i != chains.end();) {
        Chain &c = i->second; auto f = want.find(i->first);
        if (f == want.end()) {
            settled(c.wnd); if (c.shown) ShowWindow(c.wnd, SW_HIDE), c.shown = false;
            c.chain->AddRef();
            if (c.chain->Release() == 1) { HWND w = c.wnd; if (c.bright) c.bright->Release(); c.chain->Release(); DestroyWindow(w); i = chains.erase(i); continue; }
            ++i; continue;
        }
        Want &w = f->second; bool moved = false;
        if (w.parent != c.parent) SetParent(c.wnd, w.parent), c.parent = w.parent, moved = true;
        if (!EqualRect(&w.at, &c.at)) c.at = w.at, moved = true;
        bool clip = w.clips.size() != c.clips.size() || !std::equal(w.clips.begin(), w.clips.end(), c.clips.begin(), [](const RECT &a, const RECT &b) { return EqualRect(&a, &b); });
        if (clip) {
            HRGN all = CreateRectRgn(0, 0, 0, 0);
            for (RECT &r : w.clips) { HRGN one = CreateRectRgnIndirect(&r); CombineRgn(all, all, one, RGN_OR); DeleteObject(one); }
            SetWindowRgn(c.wnd, all, FALSE); c.clips = w.clips;
        }
        if (moved || !c.shown) SetWindowPos(c.wnd, HWND_TOP, c.at.left, c.at.top, c.at.right - c.at.left, c.at.bottom - c.at.top, SWP_NOACTIVATE | SWP_NOREDRAW | SWP_SHOWWINDOW);
        bool dim = w.opacity != c.opacity; if (dim) c.opacity = w.opacity, shade(c, false);
        if (moved || clip || dim || !c.shown) c.shown = kept = true, c.chain->Present(0, 0), kept = false;
        ++i;
    }
    return S_OK;
}

static HRESULT make(P *vt, P *out, HWND h = 0) { Obj *o = new Obj; o->vt = vt; o->hwnd = h; *out = o; return S_OK; }
static HRESULT WINAPI setMatrix(Obj *o, const float *m) { memcpy(o->m, m, sizeof o->m); return S_OK; }
static HRESULT WINAPI setElement(Obj *o, int r, int c, float v) { o->m[r][c] = v; return S_OK; }
static HRESULT WINAPI newMatrix(Obj *, P *out) { static P *t = table({{3, (P)setMatrix}, {5, (P)setElement}}); return make(t, out); }
static HRESULT WINAPI setOpacity(Obj *o, float v) { o->opacity = v; return S_OK; }
static HRESULT WINAPI newEffects(Obj *, P *out) { static P *t = table({{4, (P)setOpacity}}); return make(t, out); }
static HRESULT WINAPI ok2(P, P) { return S_OK; }
static HRESULT WINAPI setTransform(Obj *o, Obj *t) { hold(o->transform, t); return S_OK; }
static HRESULT WINAPI setEffect(Obj *o, Obj *e) { hold(o->effect, e); return S_OK; }
static HRESULT WINAPI setClip(Obj *o, const D2D1_RECT_F *r) { o->clip = *r; o->clipped = true; return S_OK; }
static HRESULT WINAPI setContent(Obj *o, P c) { o->content = c; return S_OK; }
static HRESULT WINAPI addVisual(Obj *o, Obj *k, BOOL, Obj *) { addref(k); o->kids.push_back(k); return S_OK; }
static HRESULT WINAPI removeVisual(Obj *o, Obj *k) {
    auto i = std::find(o->kids.begin(), o->kids.end(), k); if (i == o->kids.end()) return E_INVALIDARG;
    o->kids.erase(i); release(k); return S_OK;
}
static HRESULT WINAPI removeAll(Obj *o) { for (Obj *k : o->kids) release(k); o->kids.clear(); return S_OK; }
static HRESULT WINAPI newVisual(Obj *, P *out) {
    static P *t = table({{7, (P)setTransform}, {10, (P)setEffect}, {11, (P)ok2}, {12, (P)ok2}, {14, (P)setClip}, {15, (P)setContent}, {16, (P)addVisual}, {17, (P)removeVisual}, {18, (P)removeAll}});
    return make(t, out);
}
static HRESULT WINAPI setRoot(Obj *o, Obj *v) { hold(o->root, v); return S_OK; }
#ifdef RENIUM_TEST_KEYS
// live.py posts "ReniumHandled" after its keys and reads this property: the number of the last one the window has come to.
static LRESULT CALLBACK taken(int code, WPARAM removed, LPARAM l) {
    static UINT id = RegisterWindowMessageW(L"ReniumHandled"); MSG *m = (MSG *)l;
    // A test run (LIVE_RUN is set) posts all its input, as on a hidden desktop of Windows. Whenever a window moves, Wine itself reports the display's idle pointer, without a button, which ends a drag.
    static bool live = GetEnvironmentVariableW(L"LIVE_RUN", 0, 0); INPUT_MESSAGE_SOURCE from = {};
    if (live && code == HC_ACTION && m->message == WM_MOUSEMOVE && GetCurrentInputMessageSource(&from) && from.originId) m->message = WM_NULL;
    if (code == HC_ACTION && removed == PM_REMOVE && m->message == id) SetPropW(m->hwnd, L"ReniumHandled", (HANDLE)m->wParam);
    return CallNextHookEx(0, code, removed, l);
}
#endif
static HRESULT WINAPI newTarget(Obj *, HWND h, BOOL, P *out) {
    static P *t = table({{3, (P)setRoot}});
    SetWindowLongPtrW(h, GWL_STYLE, GetWindowLongPtrW(h, GWL_STYLE) | WS_CLIPCHILDREN); lastTarget = h;
#ifdef RENIUM_TEST_KEYS
    static HHOOK hook = SetWindowsHookExW(WH_GETMESSAGE, taken, 0, GetWindowThreadProcessId(h, 0)); (void)hook;
#endif
    HRESULT hr = make(t, out, h); targets.push_back((Obj *)*out); return hr;
}
static HRESULT WINAPI ok1(P) { return S_OK; }
static HRESULT WINAPI valid(P, BOOL *v) { *v = TRUE; return S_OK; }

void patch(P object, int slot, P with) {
    P *t = *(P **)object; DWORD old; if (t[slot] == with) return;
    VirtualProtect(t + slot, sizeof(P), PAGE_READWRITE, &old); t[slot] = with; VirtualProtect(t + slot, sizeof(P), old, &old);
}
extern "C" __declspec(dllexport) HRESULT WINAPI DCompositionCreateDevice(IDXGIDevice *d, REFIID, P *out) {
    IDXGIAdapter *a; IDXGIFactory2 *f; HRESULT hr;
    if (FAILED(hr = d->GetAdapter(&a))) return hr;
    hr = a->GetParent(__uuidof(IDXGIFactory2), (P *)&f); a->Release(); if (FAILED(hr)) return hr;
    patch(f, 24, (P)forComposition); f->Release();
    static P *t = table({{3, (P)commit}, {4, (P)ok1}, {6, (P)newTarget}, {7, (P)newVisual}, {16, (P)newMatrix}, {23, (P)newEffects}, {26, (P)valid}});
    return make(t, out);
}
extern "C" __declspec(dllexport) HRESULT WINAPI DCompositionCreateDevice2(P, REFIID, P *) { return E_NOTIMPL; }
extern "C" __declspec(dllexport) HRESULT WINAPI DCompositionCreateDevice3(P, REFIID, P *) { return E_NOTIMPL; }
extern "C" __declspec(dllexport) DWORD WINAPI DCompositionWaitForCompositorClock(UINT, const HANDLE *, DWORD ms) { Sleep(std::min<DWORD>(ms, 16)); return 0; }

// The family's fonts, closest weight, stretch and style first, as Windows returns them.
static HRESULT WINAPI matching(IDWriteFontSet *set, const WCHAR *family, DWRITE_FONT_WEIGHT weight, DWRITE_FONT_STRETCH stretch, DWRITE_FONT_STYLE style, IDWriteFontSet **out) {
    IDWriteFontSet *all = 0; HRESULT hr = S_OK;
    for (auto id : {DWRITE_FONT_PROPERTY_ID_TYPOGRAPHIC_FAMILY_NAME, DWRITE_FONT_PROPERTY_ID_WEIGHT_STRETCH_STYLE_FAMILY_NAME, DWRITE_FONT_PROPERTY_ID_WIN32_FAMILY_NAME}) {
        if (all) all->Release();
        DWRITE_FONT_PROPERTY p{id, family, L""}; all = 0;
        if (FAILED(hr = set->GetMatchingFonts(&p, 1, &all))) return hr;
        if (all->GetFontCount()) break;
    }
    std::vector<std::pair<long, IDWriteFontFaceReference *>> refs;
    for (UINT32 i = 0; i < all->GetFontCount(); i++) {
        IDWriteFontFaceReference *r; IDWriteFontFace3 *f;
        if (FAILED(all->GetFontFaceReference(i, &r))) continue;
        if (FAILED(r->CreateFontFace(&f))) { r->Release(); continue; }
        long w = f->GetWeight(), d = std::abs(w - (long)weight);
        // Windows prefers lighter faces below 400 and heavier ones above 500 when no weight fits exactly.
        if (weight < 400 ? w > weight : weight > 500 ? w < weight : false) d += 1000;
        long s = f->GetStyle() == style ? 0 : style != DWRITE_FONT_STYLE_NORMAL && f->GetStyle() != DWRITE_FONT_STYLE_NORMAL ? 1 : 2;
        refs.push_back({std::abs((long)f->GetStretch() - (long)stretch) * 100000 + s * 10000 + d, r}); f->Release();
    }
    all->Release();
    std::stable_sort(refs.begin(), refs.end(), [](auto &a, auto &b) { return a.first < b.first; });
    static IDWriteFactory3 *factory = [] { IDWriteFactory3 *f = 0; DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED, __uuidof(IDWriteFactory3), (IUnknown **)&f); return f; }();
    IDWriteFontSetBuilder *b; if (FAILED(hr = factory->CreateFontSetBuilder(&b))) return hr;
    for (auto &r : refs) { b->AddFontFaceReference(r.second); r.second->Release(); }
    hr = b->CreateFontSet(out); b->Release(); return hr;
}
// The app's first call to DirectWrite brings that lookup in. Not while the libraries load: DirectWrite loads others and waits for its own work, and then a start hung now and then.
static HRESULT WINAPI createFactory(DWRITE_FACTORY_TYPE type, REFIID id, IUnknown **out) {
    static bool once = [] {
        IDWriteFactory3 *f; IDWriteFontSetBuilder *b; IDWriteFontSet *s;
        if (FAILED(DWriteCreateFactory(DWRITE_FACTORY_TYPE_ISOLATED, __uuidof(IDWriteFactory3), (IUnknown **)&f))) return false;
        if (SUCCEEDED(f->CreateFontSetBuilder(&b))) { if (SUCCEEDED(b->CreateFontSet(&s))) patch(s, 11, (P)matching), s->Release(); b->Release(); }
        letters(f); f->Release(); return true;
    }(); (void)once;
    return DWriteCreateFactory(type, id, out);
}
BOOL WINAPI DllMain(HINSTANCE, DWORD why, P) {
    if (why != DLL_PROCESS_ATTACH) return TRUE;
    BYTE *app = (BYTE *)GetModuleHandleW(0); auto nt = (IMAGE_NT_HEADERS *)(app + ((IMAGE_DOS_HEADER *)app)->e_lfanew);
    auto lib = (IMAGE_IMPORT_DESCRIPTOR *)(app + nt->OptionalHeader.DataDirectory[IMAGE_DIRECTORY_ENTRY_IMPORT].VirtualAddress);
    P theirs = (P)GetProcAddress(GetModuleHandleW(L"dwrite.dll"), "DWriteCreateFactory");
    for (; lib->Name; lib++) for (P *slot = (P *)(app + lib->FirstThunk); *slot; slot++) if (*slot == theirs) { P *at = slot; patch(&at, 0, (P)createFactory); }
    return TRUE;
}
