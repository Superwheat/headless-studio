// Records three seconds with the two encoders of encoders.dll, asked for as Studio asks, the headers from the kind that was given: v.h264 and a.aac in the current folder, for ffprobe or any player. Says the time a picture takes.
#define INITGUID
#include <windows.h>
#include <mfapi.h>
#include <mferror.h>
#include <mftransform.h>
#include <codecapi.h>
#include <math.h>
#include <stdio.h>
#include <vector>
#define OK(x) do { HRESULT h = x; if (FAILED(h)) { printf("%s: %08lx\n", #x, h); exit(1); } } while (0)

static IMFTransform *find(const GUID &category, const GUID &major, const GUID &kind) {
    MFT_REGISTER_TYPE_INFO out{major, kind}; IMFActivate **a = 0; UINT32 n = 0; IMFTransform *t; OK(MFTEnumEx(category, 0, 0, &out, &a, &n)); printf("%u found\n", n); if (!n) exit(1); OK(a[0]->ActivateObject(IID_PPV_ARGS(&t))); return t;
}
static void take(IMFTransform *t, FILE *f, int rate, UINT32 &packets, UINT32 &keys) {
    for (;;) {
        MFT_OUTPUT_STREAM_INFO info; OK(t->GetOutputStreamInfo(0, &info)); MFT_OUTPUT_DATA_BUFFER o{}; IMFMediaBuffer *b; DWORD s, n, key = 0; BYTE *p; OK(MFCreateSample(&o.pSample)); OK(MFCreateMemoryBuffer(info.cbSize, &b)); o.pSample->AddBuffer(b);
        HRESULT hr = t->ProcessOutput(0, 1, &o, &s); if (hr == MF_E_TRANSFORM_NEED_MORE_INPUT) { b->Release(); o.pSample->Release(); return; } OK(hr);
        b->Lock(&p, 0, &n); if (rate) { int l = n + 7; BYTE h[7] = {0xff, 0xf1, (BYTE)(1 << 6 | 3 << 2), (BYTE)(2 << 6 | l >> 11), (BYTE)(l >> 3), (BYTE)(l << 5 | 0x1f), 0xfc}; fwrite(h, 1, 7, f); } fwrite(p, 1, n, f); b->Unlock();
        o.pSample->GetUINT32(MFSampleExtension_CleanPoint, (UINT32 *)&key); packets++; keys += key; b->Release(); o.pSample->Release();
    }
}
static void give(IMFTransform *t, const std::vector<BYTE> &d, LONGLONG at, LONGLONG length) {
    IMFSample *s; IMFMediaBuffer *b; BYTE *p; DWORD ready; OK(t->GetInputStatus(0, &ready)); if (!(ready & MFT_INPUT_STATUS_ACCEPT_DATA)) exit(2); OK(MFCreateSample(&s)); OK(MFCreateAlignedMemoryBuffer(d.size(), MF_16_BYTE_ALIGNMENT, &b));
    b->Lock(&p, 0, 0); memcpy(p, d.data(), d.size()); b->Unlock(); b->SetCurrentLength(d.size()); s->AddBuffer(b); s->SetSampleTime(at); s->SetSampleDuration(length); OK(t->ProcessInput(0, s, 0)); b->Release(); s->Release();
}
int wmain(int, WCHAR **v) {
    SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_APPLICATION_DIR);  // as Studio does: a bare name in the registry is not found then
    int w = _wtoi(v[1]), h = _wtoi(v[2]); OK(CoInitializeEx(0, COINIT_MULTITHREADED)); OK(MFStartup(MF_VERSION, 0)); UINT32 packets = 0, keys = 0; IMFMediaType *o, *i; UINT8 *blob; UINT32 size;
    IMFTransform *t = find(MFT_CATEGORY_VIDEO_ENCODER, MFMediaType_Video, MFVideoFormat_H264); ICodecAPI *c; static const GUID codec_api{0x901db4c7, 0x31ce, 0x41a2, {0x85, 0xdc, 0x8f, 0xa0, 0xbf, 0x41, 0xb8, 0xda}}; OK(t->QueryInterface(codec_api, (void **)&c)); VARIANT g; g.vt = VT_UI4; g.ulVal = 60; OK(c->SetValue(&CODECAPI_AVEncMPVGOPSize, &g));
    OK(MFCreateMediaType(&o)); o->SetGUID(MF_MT_MAJOR_TYPE, MFMediaType_Video); o->SetGUID(MF_MT_SUBTYPE, MFVideoFormat_H264); MFSetAttributeSize(o, MF_MT_FRAME_SIZE, w, h); MFSetAttributeRatio(o, MF_MT_FRAME_RATE, 30, 1); o->SetUINT32(MF_MT_AVG_BITRATE, 8000000); OK(t->SetOutputType(0, o, 0));
    OK(MFCreateMediaType(&i)); i->SetGUID(MF_MT_MAJOR_TYPE, MFMediaType_Video); i->SetGUID(MF_MT_SUBTYPE, MFVideoFormat_IYUV); MFSetAttributeSize(i, MF_MT_FRAME_SIZE, w, h); OK(o->GetAllocatedBlob(MF_MT_MPEG_SEQUENCE_HEADER, &blob, &size)); OK(t->SetInputType(0, i, 0)); printf("header of %u bytes\n", size);
    FILE *f = fopen("v.h264", "wb"); std::vector<BYTE> d(w * h * 3 / 2); DWORD since = GetTickCount(), used = 0;
    for (int k = 0; k < 90; k++) {
        for (int y = 0; y < h; y++) for (int x = 0; x < w; x++) d[y * w + x] = (x + k * 4) / 8 * 37 ^ y / 8 * 11; for (int y = 0; y < h / 2; y++) for (int x = 0; x < w / 2; x++) { d[w * h + y * (w / 2) + x] = x * 255 / (w / 2); d[w * h * 5 / 4 + y * (w / 2) + x] = y * 255 / (h / 2); }
        since = GetTickCount(); give(t, d, k * 333333LL, 333333); take(t, f, 0, packets, keys); used += GetTickCount() - since;
    }
    OK(t->ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)); OK(t->ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)); take(t, f, 0, packets, keys); fclose(f); printf("%u pictures, %u whole ones, %.1f ms each\n", packets, keys, used / 90.0);
    packets = keys = 0; t = find(MFT_CATEGORY_AUDIO_ENCODER, MFMediaType_Audio, MFAudioFormat_AAC); for (auto x : {&o, &i}) { OK(MFCreateMediaType(x)); (*x)->SetGUID(MF_MT_MAJOR_TYPE, MFMediaType_Audio); (*x)->SetGUID(MF_MT_SUBTYPE, x == &o ? MFAudioFormat_AAC : MFAudioFormat_PCM); (*x)->SetUINT32(MF_MT_AUDIO_BITS_PER_SAMPLE, 16); (*x)->SetUINT32(MF_MT_AUDIO_SAMPLES_PER_SECOND, 48000); (*x)->SetUINT32(MF_MT_AUDIO_NUM_CHANNELS, 2); }
    o->SetUINT32(MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 20000); OK(t->SetOutputType(0, o, 0)); OK(o->GetAllocatedBlob(MF_MT_USER_DATA, &blob, &size)); OK(t->SetInputType(0, i, 0)); printf("header of %u bytes, ends %02x %02x\n", size, blob[size - 2], blob[size - 1]);
    f = fopen("a.aac", "wb"); int n = 0; for (int k = 0; k < 300; k++) { std::vector<BYTE> s(480 * 4); for (int j = 0; j < 480; j++, n++) for (int e = 0; e < 2; e++) ((short *)s.data())[j * 2 + e] = 12000 * sin(n * 6.28318530718 * (e ? 660 : 440) / 48000); give(t, s, k * 100000LL, 100000); take(t, f, 48000, packets, keys); }
    OK(t->ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)); take(t, f, 48000, packets, keys); fclose(f); printf("%u pieces of sound\n", packets); return 0;
}
