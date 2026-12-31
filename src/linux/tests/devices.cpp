// Draw with a shared adapter (Mesa 0005), then release it between pictures so Vulkan can unload the driver (0006).
// Every device has to draw the same, also when two threads make and end theirs at the same time. Prints the threads and the memory
// without a device: neither may grow, and the driver's threads have to be gone.
//   x86_64-w64-mingw32-g++-posix -O2 -static -o devices.exe devices.cpp -ld3d11 -ldxgi -ld3dcompiler -luuid
//   wine devices.exe [ROUNDS]
// Programs that end while two threads draw, eight at once: each has to end at once with its own code and leave no process.
//   wine devices.exe leave [ROUNDS]
#include <initguid.h>
#include <windows.h>
#include <d3d11.h>
#include <d3dcompiler.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <string>

static const UINT W = 64;
static IDXGIAdapter1 *adapter;
static ID3DBlob *vertex, *compute, *pixel[3];

static ID3DBlob *build(const char *s, const char *kind)
{
    ID3DBlob *b = 0, *e = 0;
    if (FAILED(D3DCompile(s, strlen(s), 0, 0, 0, "main", kind, 0, 0, &b, &e))) { printf("no shader: %.200s\n", e ? (char *)e->GetBufferPointer() : "?"); exit(1); }
    return b;
}

// Wine asks Linux for the file, and "self" would be Wine's server. The same name could run twice: the newest is this one.
static int unix_pid()
{
    WIN32_FIND_DATAW f; int found = 0;
    HANDLE h = FindFirstFileW(L"\\\\?\\unix\\proc\\*", &f);
    if (h != INVALID_HANDLE_VALUE) do {
        int pid = _wtoi(f.cFileName); char name[32] = ""; wchar_t path[64];
        if (pid <= found) continue;
        swprintf(path, 64, L"\\\\?\\unix\\proc\\%d\\comm", pid);
        if (FILE *c = _wfopen(path, L"rb")) { fgets(name, sizeof name, c); fclose(c); }
        if (!strncmp(name, "devices.exe", 11)) found = pid;
    } while (FindNextFileW(h, &f));
    return found;
}

static void look(int pid, const char *when)
{
    wchar_t path[64]; char line[200]; swprintf(path, 64, L"\\\\?\\unix\\proc\\%d\\status", pid);
    HeapCompact(GetProcessHeap(), 0); printf("%-22s", when);
    if (FILE *f = _wfopen(path, L"rb")) {
        while (fgets(line, sizeof line, f)) if (!strncmp(line, "Threads:", 8) || !strncmp(line, "RssAnon:", 8)) printf(" %s", strtok(line, "\r\n"));
        fclose(f);
    }
    printf("\n");
}

// Count bytes because Linux can join adjacent code buffers into one mapping.
static unsigned long long code_bytes(int pid)
{
    wchar_t path[64]; swprintf(path, 64, L"\\\\?\\unix\\proc\\%d\\maps", pid);
    FILE *f = _wfopen(path, L"rb");
    if (!f) { perror("maps"); exit(1); }
    char line[256]; unsigned long long start, end, size = 0;
    while (fgets(line, sizeof line, f))
        if (strstr(line, " rwxp ") && sscanf(line, "%llx-%llx", &start, &end) == 2) size += end - start;
    fclose(f);
    return size;
}

static unsigned sum(unsigned h, ID3D11DeviceContext *c, ID3D11Resource *r, UINT rows, UINT bytes)
{
    D3D11_MAPPED_SUBRESOURCE m;
    if (FAILED(c->Map(r, 0, D3D11_MAP_READ, 0, &m))) return 0;
    for (UINT y = 0; y < rows; y++) for (UINT x = 0; x < bytes; x++) h = (h ^ ((BYTE *)m.pData)[y * m.RowPitch + x]) * 16777619u;
    c->Unmap(r, 0); return h;
}

static unsigned draw()
{
    ID3D11Device *d; ID3D11DeviceContext *c; D3D_FEATURE_LEVEL level = D3D_FEATURE_LEVEL_11_0; unsigned h = 2166136261u;
    auto driver = adapter ? D3D_DRIVER_TYPE_UNKNOWN : D3D_DRIVER_TYPE_HARDWARE;
    if (FAILED(D3D11CreateDevice(adapter, driver, 0, 0, &level, 1, D3D11_SDK_VERSION, &d, 0, &c))) { printf("no device\n"); return 0; }
    ID3D11Texture2D *to, *back; ID3D11RenderTargetView *target; ID3D11VertexShader *vs; ID3D11PixelShader *ps[3]; ID3D11ComputeShader *cs;
    D3D11_TEXTURE2D_DESC t = {W, W, 1, 1, DXGI_FORMAT_R8G8B8A8_UNORM, {1, 0}, D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET, 0, 0};
    d->CreateTexture2D(&t, 0, &to); d->CreateRenderTargetView(to, 0, &target);
    t.BindFlags = 0; t.Usage = D3D11_USAGE_STAGING; t.CPUAccessFlags = D3D11_CPU_ACCESS_READ; d->CreateTexture2D(&t, 0, &back);
    D3D11_VIEWPORT port = {0, 0, W, W, 0, 1}; c->RSSetViewports(1, &port); c->OMSetRenderTargets(1, &target, 0); c->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    d->CreateVertexShader(vertex->GetBufferPointer(), vertex->GetBufferSize(), 0, &vs); c->VSSetShader(vs, 0, 0);
    for (int i = 0; i < 3; i++) d->CreatePixelShader(pixel[i]->GetBufferPointer(), pixel[i]->GetBufferSize(), 0, &ps[i]);
    struct { DXGI_FORMAT format; UINT bytes; } kinds[] = {{DXGI_FORMAT_R8G8B8A8_UNORM, 4}, {DXGI_FORMAT_R8_UNORM, 1}, {DXGI_FORMAT_R10G10B10A2_UNORM, 4}, {DXGI_FORMAT_B8G8R8A8_UNORM_SRGB, 4}};
    D3D11_FILTER filters[] = {D3D11_FILTER_MIN_MAG_MIP_POINT, D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_FILTER_ANISOTROPIC};
    for (auto &k : kinds) {
        std::string data(32 * 32 * k.bytes * 2, 0); unsigned r = k.format; for (auto &x : data) { r = r * 1103515245 + 12345; x = char(r >> 16); }
        D3D11_SUBRESOURCE_DATA init[2] = {{data.data(), 32 * k.bytes, 0}, {data.data() + 7, 16 * k.bytes, 0}};
        D3D11_TEXTURE2D_DESC f = {32, 32, 2, 1, k.format, {1, 0}, D3D11_USAGE_IMMUTABLE, D3D11_BIND_SHADER_RESOURCE, 0, 0}; ID3D11Texture2D *from; ID3D11ShaderResourceView *view;
        d->CreateTexture2D(&f, init, &from); d->CreateShaderResourceView(from, 0, &view); c->PSSetShaderResources(0, 1, &view);
        for (auto filter : filters) {
            D3D11_SAMPLER_DESC s = {filter, D3D11_TEXTURE_ADDRESS_WRAP, D3D11_TEXTURE_ADDRESS_MIRROR, D3D11_TEXTURE_ADDRESS_CLAMP, 0, 4, D3D11_COMPARISON_NEVER, {}, 0, 9}; ID3D11SamplerState *sampler;
            d->CreateSamplerState(&s, &sampler); c->PSSetSamplers(0, 1, &sampler);
            for (auto p : ps) { float black[4] = {}; c->ClearRenderTargetView(target, black); c->PSSetShader(p, 0, 0); c->Draw(3, 0); c->CopyResource(back, to); h = sum(h, c, back, W, W * 4); }
            sampler->Release();
        }
        view->Release(); from->Release();
    }
    ID3D11Buffer *made, *read; ID3D11UnorderedAccessView *out; D3D11_BUFFER_DESC b = {4096, D3D11_USAGE_DEFAULT, D3D11_BIND_UNORDERED_ACCESS, 0, D3D11_RESOURCE_MISC_BUFFER_STRUCTURED, 4};
    d->CreateBuffer(&b, 0, &made); d->CreateUnorderedAccessView(made, 0, &out); b.Usage = D3D11_USAGE_STAGING; b.BindFlags = 0; b.CPUAccessFlags = D3D11_CPU_ACCESS_READ; d->CreateBuffer(&b, 0, &read);
    d->CreateComputeShader(compute->GetBufferPointer(), compute->GetBufferSize(), 0, &cs); c->CSSetShader(cs, 0, 0); c->CSSetUnorderedAccessViews(0, 1, &out, 0); c->Dispatch(16, 1, 1); c->CopyResource(read, made); h = sum(h, c, read, 1, 4096);
    c->ClearState(); c->Flush();
    for (IUnknown *u : {(IUnknown *)to, (IUnknown *)back, (IUnknown *)target, (IUnknown *)vs, (IUnknown *)ps[0], (IUnknown *)ps[1], (IUnknown *)ps[2], (IUnknown *)cs, (IUnknown *)made, (IUnknown *)read, (IUnknown *)out, (IUnknown *)c}) u->Release();
    if (ULONG left = d->Release()) printf("%lu references to a device are left\n", left);
    return h;
}

static unsigned right; static int rounds; static volatile LONG wrong;
static DWORD WINAPI both(void *) { for (int i = 0; i < rounds; i++) if (draw() != right) InterlockedIncrement(&wrong); return 0; }

static int processes()
{
    WIN32_FIND_DATAW f; int found = 0; HANDLE h = FindFirstFileW(L"\\\\?\\unix\\proc\\*", &f);
    if (h != INVALID_HANDLE_VALUE) do {
        char name[32] = ""; wchar_t path[64]; swprintf(path, 64, L"\\\\?\\unix\\proc\\%d\\comm", _wtoi(f.cFileName));
        if (_wtoi(f.cFileName)) if (FILE *c = _wfopen(path, L"rb")) { fgets(name, sizeof name, c); fclose(c); }
        found += !strncmp(name, "devices.exe", 11);
    } while (FindNextFileW(h, &f));
    return found;
}

static int leave(int rounds)
{
    double longest = 0; LARGE_INTEGER f, a, b; QueryPerformanceFrequency(&f); int bad = 0, before = processes();
    for (int i = 0; i < rounds; i++) {
        SECURITY_ATTRIBUTES inherit = {sizeof inherit, 0, TRUE}; HANDLE going[8], process[8]; char line[600], self[500]; GetModuleFileNameA(0, self, sizeof self);
        for (int k = 0; k < 8; k++) {
            STARTUPINFOA start = {sizeof start}; PROCESS_INFORMATION p; going[k] = CreateEventA(&inherit, TRUE, FALSE, 0);
            sprintf(line, "\"%s\" child %d %d", self, int(INT_PTR(going[k])), (i * 8 + k) * 37 % 500);
            if (!CreateProcessA(0, line, 0, 0, TRUE, 0, 0, 0, &start, &p)) { printf("no child\n"); return 1; }
            CloseHandle(p.hThread); process[k] = p.hProcess;
        }
        for (int k = 0; k < 8; k++) {
            DWORD code = 0, came = WaitForSingleObject(going[k], 60000); QueryPerformanceCounter(&a);
            DWORD ended = WaitForSingleObject(process[k], 20000); QueryPerformanceCounter(&b); GetExitCodeProcess(process[k], &code);
            if (double ms = (b.QuadPart - a.QuadPart) * 1e3 / f.QuadPart; ms > longest) longest = ms;
            if (came || ended || code != 77) { printf("child %d: event %lu, end %lu, code %lx\n", i * 8 + k, came, ended, code); bad++; }
            CloseHandle(going[k]); CloseHandle(process[k]);
        }
    }
    int now = processes(); Sleep(3000); int later = processes();
    printf("%d programs ended, the longest took %.0f ms, processes %d before, %d after, %d later, %d wrong\n", rounds * 8, longest, before, now, later, bad);
    return bad || later > before;
}

int main(int argc, char **argv)
{
    if (argc > 1 && !strcmp(argv[1], "leave")) return leave(argc > 2 ? atoi(argv[2]) : 10);
    setbuf(stdout, 0); rounds = argc > 1 ? atoi(argv[1]) : 6; int pid = unix_pid(); IDXGIFactory1 *factory;
    vertex = build("void main(uint i : SV_VertexID, out float4 p : SV_Position, out float2 u : U) { u = float2((i << 1) & 2, i & 2); p = float4(u * float2(2, -2) + float2(-1, 1), .5, 1); u = u * 2.3 - .4; }", "vs_5_0");
    compute = build("RWStructuredBuffer<uint> o; [numthreads(64, 1, 1)] void main(uint i : SV_DispatchThreadID) { uint h = i; for (int k = 0; k < 50; k++) h = h * 1103515245 + 12345; o[i] = h; }", "cs_5_0");
    const char *ways[] = {"T.Sample(S, u)", "T.SampleLevel(S, u, .6) + T.Sample(S, u.yx, int2(3, -2)) / 3", "T.Gather(S, u) - T.Load(int3(abs(u * 9), 0)) / 2"};
    for (int i = 0; i < 3; i++) pixel[i] = build((std::string("Texture2D T; SamplerState S; float4 main(float4 p : SV_Position, float2 u : U) : SV_Target { return ") + ways[i] + "; }").c_str(), "ps_5_0");
    if (argc > 3 && !strcmp(argv[1], "child")) {
        rounds = 1 << 30;
        for (int i = 0; i < 2; i++) CreateThread(0, 0, both, 0, 0, 0);
        Sleep(200 + atoi(argv[3])); SetEvent(HANDLE(INT_PTR(atoi(argv[2])))); ExitProcess(77);
    }
    look(pid, "before the driver");
    if (FAILED(CreateDXGIFactory1(IID_PPV_ARGS(&factory))) || FAILED(factory->EnumAdapters1(0, &adapter))) { printf("no adapter\n"); return 1; }
    look(pid, "adapter alone");
    for (int i = 0; i < rounds; i++) {
        DWORD start = GetTickCount(); unsigned h = draw(); char when[40]; if (!i) right = h; if (h != right || !h) wrong++;
        sprintf(when, "device %d, %lu ms", i + 1, GetTickCount() - start); look(pid, when);
    }
    HANDLE t[2]; for (auto &h : t) h = CreateThread(0, 0, both, 0, 0, 0);
    WaitForMultipleObjects(2, t, TRUE, INFINITE); look(pid, "two threads");
    adapter->Release(); factory->Release(); look(pid, "without the adapter");
    adapter = nullptr;
    auto before = code_bytes(pid);
    for (int i = 0; i < rounds; i++) if (draw() != right) wrong++;
    auto after = code_bytes(pid);
    if (after > before) { printf("code buffers grew by %llu bytes\n", after - before); wrong++; }
    printf("%08x, %ld wrong\n", right, wrong); return wrong != 0;
}
