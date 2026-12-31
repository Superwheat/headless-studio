// Textures of many kinds, read in every way with many samplers, twice. A sum for each way compares two builds of the driver
// (Mesa patch 0004), and the memory they take is printed. sampling.exe [FROM TO] draws only some of the 16 ways.
//   x86_64-w64-mingw32-g++ -O2 -static -o sampling.exe sampling.cpp -ld3d11 -ld3dcompiler_47 -lpsapi
#include <initguid.h>
#include <windows.h>
#include <d3d11.h>
#include <d3dcompiler.h>
#include <psapi.h>
#include <stdio.h>
#include <string>
#include <vector>
static ID3D11Device *d;
static ID3D11DeviceContext *c;
static UINT W = 96;
static size_t used()
{
    PROCESS_MEMORY_COUNTERS_EX m{sizeof m};
    GetProcessMemoryInfo(GetCurrentProcess(), (PROCESS_MEMORY_COUNTERS *)&m, sizeof m);
    return m.PrivateUsage >> 10;
}

static ID3DBlob *build(const std::string &s, const char *p)
{
    ID3DBlob *b = 0, *e = 0;
    HRESULT hr = D3DCompile(s.data(), s.size(), 0, 0, 0, "main", p, 0, 0, &b, &e);
    if (FAILED(hr)) printf("no shader: %.150s\n", e ? (char *)e->GetBufferPointer() : "?");
    if (e) e->Release();
    return FAILED(hr) ? nullptr : b;
}

struct Tex {
    const char *type;
    ID3D11ShaderResourceView *v;
    bool depth, whole;
};
static std::vector<Tex> tex;
static std::vector<ID3D11SamplerState *> smp, cmp;
static void add2d(DXGI_FORMAT f, DXGI_FORMAT view, UINT w, UINT h, UINT mips, UINT layers, bool cube, UINT bytes,
                  UINT block, bool depth = false, UINT samples = 1)
{
    D3D11_TEXTURE2D_DESC t{w,
                           h,
                           mips,
                           layers,
                           f,
                           {samples, 0},
                           D3D11_USAGE_DEFAULT,
                           UINT(D3D11_BIND_SHADER_RESOURCE | (depth         ? D3D11_BIND_DEPTH_STENCIL
                                                              : samples > 1 ? D3D11_BIND_RENDER_TARGET
                                                                            : 0)),
                           0,
                           UINT(cube ? D3D11_RESOURCE_MISC_TEXTURECUBE : 0)};
    std::vector<std::vector<BYTE>> data;
    std::vector<D3D11_SUBRESOURCE_DATA> init;
    unsigned r = w * 31 + h + f;
    for (UINT l = 0; l < layers; l++)
        for (UINT m = 0; m < mips; m++) {
            UINT mw = ((w >> m ? w >> m : 1u) + block - 1) / block, mh = ((h >> m ? h >> m : 1u) + block - 1) / block;
            std::vector<BYTE> b(mw * mh * bytes);
            for (auto &x : b) {
                r = r * 1103515245 + 12345;
                x = BYTE(r >> 16);
            }
            if (view == DXGI_FORMAT_R16G16B16A16_FLOAT)
                for (size_t i = 1; i < b.size(); i += 2) b[i] = (b[i] & 3) + 0x38;
            if (view == DXGI_FORMAT_R32_FLOAT)
                for (size_t i = 0; i + 4 <= b.size(); i += 4) *(float *)&b[i] = (b[i] % 100) / 99.f;
            data.push_back(b);
            init.push_back({0, mw * bytes, mw * mh * bytes});
        }
    for (size_t i = 0; i < data.size(); i++) init[i].pSysMem = data[i].data();
    ID3D11Texture2D *x = 0;
    if (FAILED(d->CreateTexture2D(&t, samples > 1 ? 0 : init.data(), &x))) {
        printf("no texture %d\n", f);
        return;
    }
    D3D11_SHADER_RESOURCE_VIEW_DESC s{};
    s.Format = view;
    if (samples > 1)
        s.ViewDimension = D3D11_SRV_DIMENSION_TEXTURE2DMS;
    else if (cube)
        s.ViewDimension = D3D11_SRV_DIMENSION_TEXTURECUBE, s.TextureCube = {0, mips};
    else if (layers > 1)
        s.ViewDimension = D3D11_SRV_DIMENSION_TEXTURE2DARRAY, s.Texture2DArray = {0, mips, 0, layers};
    else
        s.ViewDimension = D3D11_SRV_DIMENSION_TEXTURE2D, s.Texture2D = {0, mips};
    ID3D11ShaderResourceView *v = 0;
    if (FAILED(d->CreateShaderResourceView(x, &s, &v))) {
        printf("no view %d\n", view);
        x->Release();
        return;
    }
    if (samples > 1) {
        ID3D11RenderTargetView *rt;
        float col[4] = {.3f, .6f, .1f, 1};
        d->CreateRenderTargetView(x, 0, &rt);
        c->ClearRenderTargetView(rt, col);
        rt->Release();
    }
    tex.push_back({samples > 1  ? "Texture2DMS<float4>"
                   : cube       ? "TextureCube"
                   : layers > 1 ? "Texture2DArray"
                                : "Texture2D",
                   v, depth, false});
    x->Release();
}

// The sampling shader uses SV_VertexID. Bind a buffer once, then switch to a shader that reads it.
static bool vertex_stride(ID3D11Texture2D *rt, ID3D11Texture2D *rb)
{
    float data[][3] = {{-1, 1, 0}, {3, 1, 1}, {-1, -3, 1}};
    D3D11_BUFFER_DESC desc{sizeof data, D3D11_USAGE_IMMUTABLE, D3D11_BIND_VERTEX_BUFFER};
    D3D11_SUBRESOURCE_DATA init{data};
    ID3D11Buffer *buffer;
    if (FAILED(d->CreateBuffer(&desc, &init, &buffer))) return false;
    UINT stride = sizeof data[0], offset = 0;
    c->IASetVertexBuffers(0, 1, &buffer, &stride, &offset);

    auto vb = build("void main(float2 p:P, float v:V, out float4 q:SV_Position, out float2 u:U)"
                   "{ q=float4(p,0,1); u=float2(v,0); }", "vs_5_0");
    auto pb = build("float main(float4 p:SV_Position, float2 u:U):SV_Target { return u.x; }", "ps_5_0");
    D3D11_INPUT_ELEMENT_DESC attrs[] = {{"P", 0, DXGI_FORMAT_R32G32_FLOAT, 0, 0}, {"V", 0, DXGI_FORMAT_R32_FLOAT, 0, 8}};
    ID3D11InputLayout *layout;
    ID3D11PixelShader *ps;
    ID3D11VertexShader *vs;
    if (!vb || !pb || FAILED(d->CreateVertexShader(vb->GetBufferPointer(), vb->GetBufferSize(), 0, &vs)) ||
        FAILED(d->CreateInputLayout(attrs, 2, vb->GetBufferPointer(), vb->GetBufferSize(), &layout)) ||
        FAILED(d->CreatePixelShader(pb->GetBufferPointer(), pb->GetBufferSize(), 0, &ps))) return false;
    c->IASetInputLayout(layout);
    c->PSSetShader(ps, 0, 0);
    c->Draw(3, 0);
    c->VSSetShader(vs, 0, 0);
    c->Draw(3, 0);
    buffer->Release();
    layout->Release();
    vs->Release();
    ps->Release();
    vb->Release();
    pb->Release();

    c->CopyResource(rb, rt);
    D3D11_MAPPED_SUBRESOURCE m;
    if (FAILED(c->Map(rb, 0, D3D11_MAP_READ, 0, &m))) return false;
    auto row = (const unsigned short *)((const BYTE *)m.pData + W / 2 * m.RowPitch);
    unsigned red = row[W / 2 * 4];
    c->Unmap(rb, 0);
    return red >= 0x3800 && red < 0x3900; // Half float just above 0.5. A stale zero stride collapses the triangle.
}

int main(int argc, char **argv)
{
    setbuf(stdout, 0);
    D3D_FEATURE_LEVEL fl = D3D_FEATURE_LEVEL_11_0;
    HRESULT hr = D3D11CreateDevice(0, D3D_DRIVER_TYPE_HARDWARE, 0, 0, &fl, 1, D3D11_SDK_VERSION, &d, 0, &c);
    if (FAILED(hr)) {
        printf("no device %lx\n", hr);
        return 1;
    }
    size_t m0 = used();
    DWORD t0 = GetTickCount();
    DXGI_FORMAT plain[] = {
        DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, DXGI_FORMAT_B8G8R8A8_UNORM,   DXGI_FORMAT_R8_UNORM,
        DXGI_FORMAT_R8G8_UNORM,     DXGI_FORMAT_R16G16B16A16_FLOAT,  DXGI_FORMAT_R10G10B10A2_UNORM};
    UINT size[] = {4, 4, 4, 1, 2, 8, 4};
    for (int i = 0; i < 7; i++) {
        add2d(plain[i], plain[i], 64, 64, 7, 1, 0, size[i], 1);
        add2d(plain[i], plain[i], 50, 30, 1, 1, 0, size[i], 1);
    }
    add2d(DXGI_FORMAT_BC1_UNORM, DXGI_FORMAT_BC1_UNORM, 64, 64, 5, 1, 0, 8, 4);
    add2d(DXGI_FORMAT_BC3_UNORM, DXGI_FORMAT_BC3_UNORM, 64, 32, 3, 1, 0, 16, 4);
    add2d(DXGI_FORMAT_BC7_UNORM, DXGI_FORMAT_BC7_UNORM, 32, 32, 2, 1, 0, 16, 4);
    add2d(plain[0], plain[0], 32, 32, 4, 5, 0, 4, 1);
    add2d(plain[3], plain[3], 32, 32, 1, 3, 0, 1, 1);
    add2d(plain[0], plain[0], 32, 32, 6, 6, 1, 4, 1);
    add2d(DXGI_FORMAT_R32_TYPELESS, DXGI_FORMAT_R32_FLOAT, 64, 64, 1, 1, 0, 4, 1, true);
    add2d(plain[0], plain[0], 40, 40, 1, 1, 0, 4, 1, false, 4);
    for (int i = 0; i < 10; i++) {
        D3D11_FILTER f[] = {D3D11_FILTER_MIN_MAG_MIP_POINT, D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                            D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT, D3D11_FILTER_ANISOTROPIC,
                            D3D11_FILTER_MIN_LINEAR_MAG_POINT_MIP_LINEAR};
        D3D11_TEXTURE_ADDRESS_MODE a[] = {D3D11_TEXTURE_ADDRESS_WRAP, D3D11_TEXTURE_ADDRESS_CLAMP,
                                          D3D11_TEXTURE_ADDRESS_MIRROR, D3D11_TEXTURE_ADDRESS_BORDER};
        D3D11_SAMPLER_DESC s{
            f[i % 5],           a[i % 4], a[(i / 2) % 4],     a[i % 3], i == 4 ? .7f : 0.f, 4, D3D11_COMPARISON_NEVER,
            {.2f, .4f, .6f, 1}, 0,        i == 7 ? 2.f : 99.f};
        ID3D11SamplerState *x;
        d->CreateSamplerState(&s, &x);
        smp.push_back(x);
    }
    for (int i = 0; i < 2; i++) {
        D3D11_SAMPLER_DESC s{i ? D3D11_FILTER_COMPARISON_MIN_MAG_MIP_LINEAR : D3D11_FILTER_COMPARISON_MIN_MAG_MIP_POINT,
                             D3D11_TEXTURE_ADDRESS_CLAMP,
                             D3D11_TEXTURE_ADDRESS_CLAMP,
                             D3D11_TEXTURE_ADDRESS_CLAMP,
                             0,
                             1,
                             D3D11_COMPARISON_LESS_EQUAL,
                             {},
                             0,
                             99};
        ID3D11SamplerState *x;
        d->CreateSamplerState(&s, &x);
        cmp.push_back(x);
    }
    ID3D11Texture2D *rt, *rb;
    D3D11_TEXTURE2D_DESC t{
        W, W, 1, 1, DXGI_FORMAT_R16G16B16A16_FLOAT, {1, 0}, D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET, 0, 0};
    d->CreateTexture2D(&t, 0, &rt);
    t.BindFlags = 0;
    t.Usage = D3D11_USAGE_STAGING;
    t.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    d->CreateTexture2D(&t, 0, &rb);
    ID3D11RenderTargetView *rv;
    d->CreateRenderTargetView(rt, 0, &rv);
    D3D11_VIEWPORT vp{0, 0, (float)W, (float)W, 0, 1};
    c->RSSetViewports(1, &vp);
    c->OMSetRenderTargets(1, &rv, 0);
    c->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    ID3DBlob *vb =
        build("void main(uint i : SV_VertexID, out float4 p : SV_Position, out float2 u : U) { u = float2((i << 1) & "
              "2, i & 2); p = float4(u * float2(2, -2) + float2(-1, 1), .5, 1); u = u * 2.3 - .4; }",
              "vs_5_0");
    if (!vb) return 1;
    ID3D11VertexShader *vs;
    d->CreateVertexShader(vb->GetBufferPointer(), vb->GetBufferSize(), 0, &vs);
    c->VSSetShader(vs, 0, 0);
    const char *ways[] = {"T.Sample(S, q)",
                          "T.SampleLevel(S, q, 1.4)",
                          "T.SampleBias(S, q, .8)",
                          "T.SampleGrad(S, q, ddx(q) * 3, ddy(q))",
                          "T.Gather(S, q)",
                          "T.GatherGreen(S, q)",
                          "T.GatherAlpha(S, q)",
                          "T.Sample(S, q, int2(3, -2))",
                          "T.SampleLevel(S, q, 0, int2(-1, 4))",
                          "Z.SampleCmp(K, q, .5)",
                          "Z.SampleCmpLevelZero(K, q, .3)",
                          "Z.GatherCmp(K, q, .4)",
                          "load",
                          "size",
                          "T.CalculateLevelOfDetail(S, q)",
                          "vertex"};
    std::vector<ID3D11ShaderResourceView *> none(1);
    size_t m1 = 0;
    unsigned all = 2166136261u;
    int drawn = 0;
    for (int round = 0; round < 2; round++)
        for (int k = argc > 1 ? atoi(argv[1]) : 0; k < (argc > 2 ? atoi(argv[2]) : 16); k++) {
            unsigned h = 2166136261u;
            int n = 0;
            std::string w = ways[k];
            for (const char *type : {"Texture2D", "Texture2DArray", "TextureCube", "Texture2DMS<float4>"}) {
                bool arr = strstr(type, "Array"), cube = strstr(type, "Cube"), ms = strstr(type, "MS"),
                     offs = w.find("int2") != w.npos, isz = w[0] == 'Z';
                if (ms != false && w != "load" && w != "size") continue;
                if ((cube || arr) && (offs || isz)) continue;
                if (cube && w == "load") continue;
                std::string e = w;
                if (w == "load")
                    e = ms    ? "T.Load(int2(abs(u * 9)), 2)"
                        : arr ? "T.Load(int4(abs(u * 9), 1, 0))"
                              : "T.Load(int3(abs(u * 9), 0))";
                if (w == "size") e = ms ? "dims3()" : arr ? "dims4()" : "dims()";
                if (w == "vertex") e = "T.SampleLevel(S, q.yx" + std::string(cube || arr ? "x" : "") + ", 2)";
                if (w == "T.CalculateLevelOfDetail(S, q)" && arr) e = "T.CalculateLevelOfDetail(S, q.xy)";
                std::string s = std::string(type) + " T : register(t0); Texture2D Z : register(t0); SamplerState S : "
                                                    "register(s0); SamplerComparisonState K : register(s1);\n";
                if (!isz) s.replace(s.find("Texture2D Z : register(t0);"), 27, "", 0);
                s += ms ? "float4 dims3() { uint a, b, n; T.GetDimensions(a, b, n); return float4(a, b, n, 1); }\n"
                     : arr
                         ? "float4 dims4() { uint a, b, l, n; T.GetDimensions(0, a, b, l, n); return float4(a, b, l, "
                           "n); }\n"
                         : "float4 dims() { uint a, b, n; T.GetDimensions(0, a, b, n); return float4(a, b, n, 1); }\n";
                if (w != "size" || isz)
                    s.erase(s.find("float4 dims"), s.find("\n", s.find("float4 dims")) - s.find("float4 dims"));
                if (isz) s.erase(0, s.find("Texture2D Z"));
                s += "float4 main(float4 p : SV_Position, float2 u : U) : SV_Target { " +
                     std::string(cube  ? "float3 q = float3(u, .7 - u.x);"
                                 : arr ? "float3 q = float3(u, u.x * 3);"
                                       : "float2 q = u;") +
                     " return " + e + "; }";
                ID3DBlob *b = build(s, "ps_5_0");
                if (!b) continue;
                ID3D11PixelShader *ps;
                d->CreatePixelShader(b->GetBufferPointer(), b->GetBufferSize(), 0, &ps);
                b->Release();
                c->PSSetShader(ps, 0, 0);
                for (auto &x : tex) {
                    if (strcmp(x.type, type) || isz != x.depth) continue;
                    c->PSSetShaderResources(0, 1, &x.v);
                    for (size_t q = 0; q < smp.size(); q++) {
                        if ((w == "load" || w == "size") && q) break;
                        if (isz && q >= cmp.size()) break;
                        c->PSSetSamplers(0, 1, &smp[q]);
                        if (isz) c->PSSetSamplers(1, 1, &cmp[q]);
                        float col[4] = {};
                        c->ClearRenderTargetView(rv, col);
                        c->Draw(3, 0);
                        c->CopyResource(rb, rt);
                        D3D11_MAPPED_SUBRESOURCE m;
                        c->Map(rb, 0, D3D11_MAP_READ, 0, &m);
                        for (UINT y = 0; y < W; y++)
                            for (UINT i = 0; i < W * 8; i++)
                                h = (h ^ ((BYTE *)m.pData)[y * m.RowPitch + i]) * 16777619u;
                        c->Unmap(rb, 0);
                        n++;
                    }
                }
                ps->Release();
            }
            printf("%d %-38s %4d pictures %08x\n", round, ways[k], n, h);
            all = (all ^ h) * 16777619u;
            drawn += n;
            if (round == 0) m1 = used();
        }
    printf("total %d pictures, sum %08x\nmemory: %zu KiB more after the first round, %zu after both, %lu ms\n", drawn,
           all, m1 - m0, used() - m0, GetTickCount() - t0);
    if (!vertex_stride(rt, rb)) {
        puts("wrong vertex stride after shader change");
        return 1;
    }

    // Let the driver join its workers before Wine tears down the process.
    for (auto &x : tex) x.v->Release();
    for (auto *x : smp) x->Release();
    for (auto *x : cmp) x->Release();
    IUnknown *objects[] = {vb, vs, rt, rb, rv, c, d};
    for (auto *x : objects) x->Release();
    return 0;
}
