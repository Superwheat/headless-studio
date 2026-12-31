// The two encoders of Windows with which Studio records a video (F12), under Windows' own names: Wine has none that works without other programs.
// The picture goes to Cisco's OpenH264, which each computer loads from Cisco itself (renium-setup, docs/linux.md) and RENIUM_OPENH264 names; the sound to vo-aacenc, built into this file.
#define INITGUID
#include <windows.h>
#include <mfapi.h>
#include <mferror.h>
#include <mftransform.h>
#include <codecapi.h>
#include <wmcodecdsp.h>
#include <deque>
#include <string>
#include "codec_api.h"
extern "C" {
#include "voAAC.h"
#include "cmnMemory.h"
}
using namespace std;

static const GUID codec_api{0x901db4c7, 0x31ce, 0x41a2, {0x85, 0xdc, 0x8f, 0xa0, 0xbf, 0x41, 0xb8, 0xda}};  // IID_ICodecAPI
struct Packet { string data; double at, length; bool key; };

struct Encoder final : IMFTransform, ICodecAPI {
    LONG refs = 1; bool video; IMFMediaType *in = 0, *out = 0; IMFAttributes *attributes = 0; deque<Packet> ready;
    ISVCEncoder *h264 = 0; UINT32 width = 0, height = 0, gop = 0;
    VO_AUDIO_CODECAPI aac{}; VO_HANDLE sound = 0; UINT32 rate = 0, channels = 0; string waiting; double from = 0;

    Encoder(bool video) : video(video) { MFCreateAttributes(&attributes, 1); }
    ~Encoder() { stop(); for (IUnknown *p : {(IUnknown *)in, (IUnknown *)out, (IUnknown *)attributes}) if (p) p->Release(); }
    static HMODULE cisco() { static HMODULE m = [] { WCHAR path[MAX_PATH]; return GetEnvironmentVariableW(L"RENIUM_OPENH264", path, MAX_PATH) ? LoadLibraryW(path) : 0; }(); return m; }
    void stop() {
        if (h264) { h264->Uninitialize(); ((void (*)(ISVCEncoder *))GetProcAddress(cisco(), "WelsDestroySVCEncoder"))(h264); h264 = 0; }
        if (sound) { aac.Uninit(sound); sound = 0; }
        ready.clear(); waiting.clear();
    }

    // As in Windows the encoder starts when its output's kind is set, and writes what a player has to know beforehand into the very object it was given: Studio looks for it there.
    HRESULT start() {
        stop(); return video ? picture() : tone();
    }
    HRESULT picture() {
        UINT32 bits = 0, frames = 30, per = 1; MFGetAttributeSize(out, MF_MT_FRAME_SIZE, &width, &height); MFGetAttributeRatio(out, MF_MT_FRAME_RATE, &frames, &per); out->GetUINT32(MF_MT_AVG_BITRATE, &bits);
        auto create = (int (*)(ISVCEncoder **))GetProcAddress(cisco(), "WelsCreateSVCEncoder"); if (!create || create(&h264)) return MF_E_TOPO_CODEC_NOT_FOUND;
        int quiet = WELS_LOG_QUIET; h264->SetOption(ENCODER_OPTION_TRACE_LEVEL, &quiet);
        SEncParamExt p; h264->GetDefaultParams(&p); p.iUsageType = CAMERA_VIDEO_REAL_TIME; p.iPicWidth = width; p.iPicHeight = height; p.iTargetBitrate = bits; p.iRCMode = RC_BITRATE_MODE; p.fMaxFrameRate = (float)frames / max(per, 1u);
        p.uiIntraPeriod = gop ? gop : (int)p.fMaxFrameRate * 2; p.eSpsPpsIdStrategy = CONSTANT_ID; p.iEntropyCodingModeFlag = 1; p.bEnableFrameSkip = false; p.iMultipleThreadIdc = 0;
        auto &l = p.sSpatialLayers[0]; l.iVideoWidth = width; l.iVideoHeight = height; l.fFrameRate = p.fMaxFrameRate; l.iSpatialBitrate = bits; l.uiProfileIdc = PRO_MAIN; l.sSliceArgument.uiSliceMode = SM_FIXEDSLCNUM_SLICE; l.sSliceArgument.uiSliceNum = 0;
        SFrameBSInfo info{}; if (h264->InitializeExt(&p) || h264->EncodeParameterSets(&info)) return MF_E_INVALIDMEDIATYPE;
        string head = bytes(info); return out->SetBlob(MF_MT_MPEG_SEQUENCE_HEADER, (BYTE *)head.data(), head.size());
    }
    static string bytes(const SFrameBSInfo &info) {
        string s; for (int i = 0; i < info.iLayerNum; i++) { auto &l = info.sLayerInfo[i]; int n = 0; for (int k = 0; k < l.iNalCount; k++) n += l.pNalLengthInByte[k]; s.append((char *)l.pBsBuf, n); } return s;
    }
    HRESULT tone() {
        static VO_MEM_OPERATOR memory{cmnMemAlloc, cmnMemFree, cmnMemSet, cmnMemCopy, cmnMemCheck}; VO_CODEC_INIT_USERDATA with{}; with.memflag = VO_IMF_USERMEMOPERATOR; with.memData = &memory;
        UINT32 bits = 0; out->GetUINT32(MF_MT_AUDIO_SAMPLES_PER_SECOND, &rate); out->GetUINT32(MF_MT_AUDIO_NUM_CHANNELS, &channels);
        if (FAILED(out->GetUINT32(MF_MT_AUDIO_AVG_BYTES_PER_SECOND, &bits)) || !bits) bits = 16000;
        static const UINT32 rates[] = {96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000}; WORD i = 0; while (i < size(rates) && rates[i] != rate) i++;
        AACENC_PARAM p{(int)rate, (int)bits * 8, (short)channels, 0}; voGetAACEncAPI(&aac);
        if (i == size(rates) || aac.Init(&sound, VO_AUDIO_CodingAAC, &with) || aac.SetParam(sound, VO_PID_AAC_ENCPARAM, &p)) return MF_E_INVALIDMEDIATYPE;
        // HEAACWAVEINFO without its first part, then the AudioSpecificConfig: AAC-LC, rate, channels
        WORD c = 2 << 11 | i << 7 | channels << 3; BYTE head[14] = {0, 0, 0x29}; head[12] = c >> 8; head[13] = c; return out->SetBlob(MF_MT_USER_DATA, head, sizeof head);
    }

    HRESULT show(BYTE *data, DWORD size, double at, double length) {
        if (size < width * height * 3 / 2) return MF_E_BUFFERTOOSMALL;
        SSourcePicture s{}; s.iColorFormat = videoFormatI420; s.iPicWidth = width; s.iPicHeight = height; s.iStride[0] = width; s.iStride[1] = s.iStride[2] = width / 2; s.uiTimeStamp = (long long)(at / 10000);
        s.pData[0] = data; s.pData[1] = data + width * height; s.pData[2] = s.pData[1] + width * height / 4;
        SFrameBSInfo info{}; if (h264->EncodeFrame(&s, &info)) return E_FAIL;
        if (info.eFrameType != videoFrameTypeSkip) ready.push_back({bytes(info), at, length, info.eFrameType == videoFrameTypeIDR});
        return S_OK;
    }
    HRESULT hear() {
        size_t part = 2048 * channels; double length = 1024e7 / rate;
        for (; waiting.size() >= part; waiting.erase(0, part), from += length) {
            BYTE to[8192]; VO_CODECBUFFER i{(VO_PBYTE)waiting.data(), (VO_U32)part}, o{to, sizeof to}; VO_AUDIO_OUTPUTINFO info{};
            aac.SetInputData(sound, &i); if (aac.GetOutputData(sound, &o, &info)) return E_FAIL; ready.push_back({string((char *)to, o.Length), from, length, true});
        }
        return S_OK;
    }

    HRESULT WINAPI QueryInterface(REFIID id, void **p) override {
        if (id == IID_IUnknown || id == IID_IMFTransform) *p = (IMFTransform *)this; else if (id == codec_api && video) *p = (ICodecAPI *)this; else { *p = 0; return E_NOINTERFACE; }
        AddRef(); return S_OK;
    }
    ULONG WINAPI AddRef() override { return InterlockedIncrement(&refs); }
    ULONG WINAPI Release() override { LONG n = InterlockedDecrement(&refs); if (!n) delete this; return n; }

    HRESULT WINAPI GetStreamLimits(DWORD *a, DWORD *b, DWORD *c, DWORD *d) override { *a = *b = *c = *d = 1; return S_OK; }
    HRESULT WINAPI GetStreamCount(DWORD *a, DWORD *b) override { *a = *b = 1; return S_OK; }
    HRESULT WINAPI GetStreamIDs(DWORD, DWORD *, DWORD, DWORD *) override { return E_NOTIMPL; }
    HRESULT WINAPI GetInputStreamInfo(DWORD, MFT_INPUT_STREAM_INFO *i) override { *i = {}; i->dwFlags = MFT_INPUT_STREAM_WHOLE_SAMPLES; i->cbSize = video ? width * height * 3 / 2 : 0; return S_OK; }
    HRESULT WINAPI GetOutputStreamInfo(DWORD, MFT_OUTPUT_STREAM_INFO *i) override { *i = {}; i->dwFlags = MFT_OUTPUT_STREAM_WHOLE_SAMPLES | MFT_OUTPUT_STREAM_SINGLE_SAMPLE_PER_BUFFER; i->cbSize = video ? max(width * height * 3 / 2, 65536u) : 8192; return S_OK; }
    HRESULT WINAPI GetAttributes(IMFAttributes **a) override { (*a = attributes)->AddRef(); return S_OK; }
    HRESULT WINAPI GetInputStreamAttributes(DWORD, IMFAttributes **) override { return E_NOTIMPL; }
    HRESULT WINAPI GetOutputStreamAttributes(DWORD, IMFAttributes **) override { return E_NOTIMPL; }
    HRESULT WINAPI DeleteInputStream(DWORD) override { return E_NOTIMPL; }
    HRESULT WINAPI AddInputStreams(DWORD, DWORD *) override { return E_NOTIMPL; }
    static HRESULT copy(IMFMediaType *from, IMFMediaType **to) { if (!from) return MF_E_TRANSFORM_TYPE_NOT_SET; HRESULT hr = MFCreateMediaType(to); return FAILED(hr) ? hr : from->CopyAllItems(*to); }
    HRESULT WINAPI GetInputAvailableType(DWORD, DWORD i, IMFMediaType **t) override { return i ? MF_E_NO_MORE_TYPES : copy(in, t); }
    HRESULT WINAPI GetOutputAvailableType(DWORD, DWORD i, IMFMediaType **t) override { return i ? MF_E_NO_MORE_TYPES : copy(out, t); }
    HRESULT WINAPI GetInputCurrentType(DWORD, IMFMediaType **t) override { return copy(in, t); }
    HRESULT WINAPI GetOutputCurrentType(DWORD, IMFMediaType **t) override { return copy(out, t); }
    HRESULT set(IMFMediaType *&mine, IMFMediaType *t, DWORD flags, const GUID &kind) {
        GUID g{}; if (t && (FAILED(t->GetGUID(MF_MT_SUBTYPE, &g)) || g != kind)) return MF_E_INVALIDMEDIATYPE; if (flags & MFT_SET_TYPE_TEST_ONLY) return S_OK;
        if (t) t->AddRef(); if (mine) mine->Release(); mine = t; if (&mine == &in) return S_OK; if (t) return start(); stop(); return S_OK;
    }
    HRESULT WINAPI SetInputType(DWORD, IMFMediaType *t, DWORD flags) override { return set(in, t, flags, video ? MFVideoFormat_IYUV : MFAudioFormat_PCM); }
    HRESULT WINAPI SetOutputType(DWORD, IMFMediaType *t, DWORD flags) override { return set(out, t, flags, video ? MFVideoFormat_H264 : MFAudioFormat_AAC); }
    HRESULT WINAPI GetInputStatus(DWORD, DWORD *s) override { *s = MFT_INPUT_STATUS_ACCEPT_DATA; return S_OK; }
    HRESULT WINAPI GetOutputStatus(DWORD *s) override { *s = ready.empty() ? 0 : MFT_OUTPUT_STATUS_SAMPLE_READY; return S_OK; }
    HRESULT WINAPI SetOutputBounds(LONGLONG, LONGLONG) override { return E_NOTIMPL; }
    HRESULT WINAPI ProcessEvent(DWORD, IMFMediaEvent *) override { return E_NOTIMPL; }
    HRESULT WINAPI ProcessMessage(MFT_MESSAGE_TYPE m, ULONG_PTR) override {
        if (m == MFT_MESSAGE_COMMAND_FLUSH) { ready.clear(); waiting.clear(); }
        if (m == MFT_MESSAGE_COMMAND_DRAIN && sound && !waiting.empty()) { waiting.resize(2048 * channels); return hear(); }
        return S_OK;
    }
    HRESULT WINAPI ProcessInput(DWORD, IMFSample *s, DWORD) override {
        if (!in || (!h264 && !sound)) return MF_E_TRANSFORM_TYPE_NOT_SET;
        LONGLONG at = 0, length = 0; IMFMediaBuffer *b; BYTE *data; DWORD n; s->GetSampleTime(&at); s->GetSampleDuration(&length); HRESULT hr = s->ConvertToContiguousBuffer(&b); if (FAILED(hr)) return hr;
        if (SUCCEEDED(hr = b->Lock(&data, 0, &n))) { if (video) hr = show(data, n, at, length); else { if (waiting.empty()) from = at; waiting.append((char *)data, n); hr = hear(); } b->Unlock(); }
        b->Release(); return hr;
    }
    HRESULT WINAPI ProcessOutput(DWORD, DWORD, MFT_OUTPUT_DATA_BUFFER *o, DWORD *status) override {
        *status = 0; if (ready.empty()) return MF_E_TRANSFORM_NEED_MORE_INPUT; if (!o->pSample) return E_INVALIDARG;
        Packet &p = ready.front(); IMFMediaBuffer *b; BYTE *to; DWORD most; HRESULT hr = o->pSample->GetBufferByIndex(0, &b); if (FAILED(hr)) return hr;
        if (SUCCEEDED(hr = b->Lock(&to, &most, 0))) { if (most < p.data.size()) hr = MF_E_BUFFERTOOSMALL; else memcpy(to, p.data.data(), p.data.size()); b->Unlock(); if (SUCCEEDED(hr)) hr = b->SetCurrentLength(p.data.size()); }
        b->Release(); if (FAILED(hr)) return hr;
        o->pSample->SetSampleTime((LONGLONG)p.at); o->pSample->SetSampleDuration((LONGLONG)p.length); o->pSample->SetUINT32(MFSampleExtension_CleanPoint, p.key); o->dwStatus = 0; ready.pop_front(); return S_OK;
    }

    HRESULT WINAPI SetValue(const GUID *what, VARIANT *v) override { if (*what == CODECAPI_AVEncMPVGOPSize) gop = v->ulVal; if (*what == CODECAPI_AVEncVideoForceKeyFrame && h264) h264->ForceIntraFrame(true); return S_OK; }
    HRESULT WINAPI IsSupported(const GUID *) override { return S_OK; }
    HRESULT WINAPI IsModifiable(const GUID *) override { return S_OK; }
    HRESULT WINAPI GetParameterRange(const GUID *, VARIANT *, VARIANT *, VARIANT *) override { return E_NOTIMPL; }
    HRESULT WINAPI GetParameterValues(const GUID *, VARIANT **, ULONG *) override { return E_NOTIMPL; }
    HRESULT WINAPI GetDefaultValue(const GUID *, VARIANT *) override { return E_NOTIMPL; }
    HRESULT WINAPI GetValue(const GUID *, VARIANT *) override { return E_NOTIMPL; }
    HRESULT WINAPI RegisterForEvent(const GUID *, LONG_PTR) override { return S_OK; }
    HRESULT WINAPI UnregisterForEvent(const GUID *) override { return S_OK; }
    HRESULT WINAPI SetAllDefaults() override { return S_OK; }
    HRESULT WINAPI SetValueWithNotify(const GUID *what, VARIANT *v, GUID **, ULONG *) override { return SetValue(what, v); }
    HRESULT WINAPI SetAllDefaultsWithNotify(GUID **, ULONG *) override { return S_OK; }
    HRESULT WINAPI GetAllSettings(IStream *) override { return E_NOTIMPL; }
    HRESULT WINAPI SetAllSettings(IStream *) override { return E_NOTIMPL; }
    HRESULT WINAPI SetAllSettingsWithNotify(IStream *, GUID **, ULONG *) override { return E_NOTIMPL; }
};

struct Factory : IClassFactory {
    bool video; Factory(bool video) : video(video) {}
    HRESULT WINAPI QueryInterface(REFIID id, void **p) override { *p = id == IID_IUnknown || id == IID_IClassFactory ? this : 0; return *p ? S_OK : E_NOINTERFACE; }
    ULONG WINAPI AddRef() override { return 1; }
    ULONG WINAPI Release() override { return 1; }
    HRESULT WINAPI CreateInstance(IUnknown *, REFIID id, void **p) override { Encoder *e = new Encoder(video); HRESULT hr = e->QueryInterface(id, p); e->Release(); return hr; }
    HRESULT WINAPI LockServer(BOOL) override { return S_OK; }
};

extern "C" HRESULT WINAPI DllGetClassObject(REFCLSID c, REFIID id, void **p) {
    static Factory video(true), sound(false); *p = 0; return c == CLSID_CMSH264EncoderMFT ? video.QueryInterface(id, p) : c == CLSID_AACMFTEncoder ? sound.QueryInterface(id, p) : CLASS_E_CLASSNOTAVAILABLE;
}
extern "C" HRESULT WINAPI DllCanUnloadNow() { return S_FALSE; }
