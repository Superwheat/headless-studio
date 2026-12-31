// Sound without the computer's devices, and in recordings. As in the Windows build (sound.rs) Studio finds one
// device, ours, which takes the samples in the time they would play. Nobody hears them, a test keeps no computer
// awake, and there is no microphone.
#import <AudioToolbox/AudioToolbox.h>
#import <CoreAudio/CoreAudio.h>
#import <Foundation/Foundation.h>
#include <atomic>
#include <dlfcn.h>
#include <mach/mach_time.h>
#include <map>
#include <mutex>
#include <thread>
#include <vector>

extern bool timestamp(NSString *, uint64_t);

namespace {
struct Mix {
    ExtAudioFileRef file;
    uint64_t first = 0, frames = 0;
    double rate;
    bool failed = false;
};
std::mutex guard;
std::map<unsigned long long, Mix> mixes;
std::atomic<bool> recording;
struct Unit *output; // the latest one that plays
AudioStreamBasicDescription source;

void rendered(Unit *unit, UInt32 frames, const AudioBufferList *audio) {
    if (!recording) return;
    // The mixer must never wait for the filesystem or a frame being encoded.
    std::unique_lock<std::mutex> lock(guard, std::try_to_lock);
    if (!lock || output != unit) return;
    for (auto &item : mixes) {
        auto &mix = item.second;
        if (!mix.first) mix.first = clock_gettime_nsec_np(CLOCK_REALTIME);
        mix.frames += frames;
        if (ExtAudioFileWriteAsync(mix.file, frames, audio)) mix.failed = true;
    }
}

// Whether Studio itself calls. Everybody else in the process has the real devices.
bool studio(void *caller) {
    Dl_info info;
    return dladdr(caller, &info) && strstr(info.dli_fname, "/MacOS/ReniumEngine");
}

const AudioObjectID DEVICE = 'reni';
template <class T> OSStatus give(T value, UInt32 *size, void *to) {
    if (to && *size < sizeof value) return kAudioHardwareBadPropertySizeError;
    *size = sizeof value;
    if (to) memcpy(to, &value, sizeof value);
    return noErr;
}
// What Studio asks about the devices. Without `to` it wants the size of the answer.
OSStatus tell(AudioObjectID object, const AudioObjectPropertyAddress *what, UInt32 *size, void *to) {
    if (object == kAudioObjectSystemObject) switch (what->mSelector) {
        case kAudioHardwarePropertyDevices:
        case kAudioHardwarePropertyDefaultOutputDevice: return give(DEVICE, size, to);
        case kAudioHardwarePropertyDefaultInputDevice: return give(kAudioObjectUnknown, size, to);
    } else switch (what->mSelector) {
        case kAudioObjectPropertyName:
        case kAudioDevicePropertyDeviceUID: return give(CFSTR("Renium"), size, to);
        case kAudioDevicePropertyTransportType: return give((UInt32)kAudioDeviceTransportTypeBuiltIn, size, to);
        case kAudioDevicePropertyLatency: return give((UInt32)0, size, to);
        case kAudioDevicePropertyNominalSampleRate: return give((Float64)48000, size, to);
        case kAudioDevicePropertyPreferredChannelLayout:
            return give(AudioChannelLayout{kAudioChannelLayoutTag_Stereo}, size, to);
        case kAudioDevicePropertyStreams:
            if (what->mScope != kAudioDevicePropertyScopeInput) return give(DEVICE + 1, size, to);
            *size = 0;
            return noErr;
    }
    return kAudioHardwareUnknownPropertyError;
}

// Studio's mixer fills a unit's buffer whenever its device has played the last one.
struct Unit {
    AURenderCallbackStruct fill;
    AudioStreamBasicDescription format;
    std::atomic<bool> plays;
    std::thread clock;
};
void play(Unit *unit) {
    pthread_setname_np("Renium sound");
    pthread_set_qos_class_self_np(QOS_CLASS_USER_INTERACTIVE, 0);
    const UInt32 frames = 512; // as macOS has it
    mach_timebase_info_data_t base;
    mach_timebase_info(&base);
    double length = 1e9 * base.denom / base.numer * frames / unit->format.mSampleRate;
    std::vector<char> samples(frames * unit->format.mBytesPerFrame);
    AudioTimeStamp at = {};
    at.mFlags = kAudioTimeStampSampleHostTimeValid;
    for (double next = mach_absolute_time(); unit->plays; at.mSampleTime += frames) {
        auto now = mach_absolute_time();
        // What it missed while the process or the computer stood still isn't played afterwards.
        if (now > next + 10 * length) next = now;
        at.mHostTime = now + length;
        AudioBufferList audio = {1, {{unit->format.mChannelsPerFrame, (UInt32)samples.size(), samples.data()}}};
        AudioUnitRenderActionFlags flags = 0;
        unit->fill.inputProc(unit->fill.inputProcRefCon, &flags, &at, 0, frames, &audio);
        rendered(unit, frames, &audio);
        mach_wait_until(next += length);
    }
}

OSStatus askSize(AudioObjectID object, const AudioObjectPropertyAddress *what, UInt32 length, const void *with, UInt32 *size) {
    if (!studio(__builtin_return_address(0))) return AudioObjectGetPropertyDataSize(object, what, length, with, size);
    return tell(object, what, size, nullptr);
}
OSStatus ask(AudioObjectID object, const AudioObjectPropertyAddress *what, UInt32 length, const void *with, UInt32 *size, void *to) {
    if (!studio(__builtin_return_address(0))) return AudioObjectGetPropertyData(object, what, length, with, size, to);
    return tell(object, what, size, to);
}
// Other devices can come and go. Ours stays.
OSStatus hear(AudioObjectID object, const AudioObjectPropertyAddress *what, AudioObjectPropertyListenerProc ear, void *with) {
    return studio(__builtin_return_address(0)) ? noErr : AudioObjectAddPropertyListener(object, what, ear, with);
}
OSStatus ignore(AudioObjectID object, const AudioObjectPropertyAddress *what, AudioObjectPropertyListenerProc ear, void *with) {
    return studio(__builtin_return_address(0)) ? noErr : AudioObjectRemovePropertyListener(object, what, ear, with);
}
AudioComponent find(AudioComponent after, const AudioComponentDescription *kind) {
    return studio(__builtin_return_address(0)) ? (AudioComponent)&DEVICE : AudioComponentFindNext(after, kind);
}
OSStatus make(AudioComponent kind, AudioUnit *unit) {
    if (!studio(__builtin_return_address(0))) return AudioComponentInstanceNew(kind, unit);
    *unit = (AudioUnit) new Unit();
    return noErr;
}
OSStatus set(AudioUnit unit, AudioUnitPropertyID what, AudioUnitScope scope, AudioUnitElement bus, const void *value, UInt32 size) {
    if (!studio(__builtin_return_address(0))) return AudioUnitSetProperty(unit, what, scope, bus, value, size);
    if (what == kAudioUnitProperty_StreamFormat) ((Unit *)unit)->format = *(const AudioStreamBasicDescription *)value;
    if (what == kAudioUnitProperty_SetRenderCallback) ((Unit *)unit)->fill = *(const AURenderCallbackStruct *)value;
    return noErr;
}
// Studio asks for the format of the device, but doesn't use the answer.
OSStatus get(AudioUnit unit, AudioUnitPropertyID what, AudioUnitScope scope, AudioUnitElement bus, void *value, UInt32 *size) {
    return studio(__builtin_return_address(0)) ? noErr : AudioUnitGetProperty(unit, what, scope, bus, value, size);
}
OSStatus prepare(AudioUnit unit) {
    return studio(__builtin_return_address(0)) ? noErr : AudioUnitInitialize(unit);
}
OSStatus forget(AudioUnit unit) {
    return studio(__builtin_return_address(0)) ? noErr : AudioUnitUninitialize(unit);
}
OSStatus start(AudioUnit started) {
    if (!studio(__builtin_return_address(0))) return AudioOutputUnitStart(started);
    auto unit = (Unit *)started;
    if (unit->plays.exchange(true)) return noErr;
    {
        std::lock_guard<std::mutex> lock(guard);
        output = unit;
        source = unit->format;
    }
    unit->clock = std::thread(play, unit);
    return noErr;
}
OSStatus stop(AudioUnit stopped) {
    if (!studio(__builtin_return_address(0))) return AudioOutputUnitStop(stopped);
    auto unit = (Unit *)stopped;
    if (unit->plays.exchange(false)) unit->clock.join();
    return noErr;
}
OSStatus end(AudioUnit ended) {
    if (!studio(__builtin_return_address(0))) return AudioComponentInstanceDispose(ended);
    delete (Unit *)ended;
    return noErr;
}
#define REPLACE(ours, theirs) __attribute__((used, section("__DATA,__interpose"))) \
    const struct { __typeof__(&theirs) use, orig; } pair_##ours = {ours, theirs}
REPLACE(askSize, AudioObjectGetPropertyDataSize);
REPLACE(ask, AudioObjectGetPropertyData);
REPLACE(hear, AudioObjectAddPropertyListener);
REPLACE(ignore, AudioObjectRemovePropertyListener);
REPLACE(find, AudioComponentFindNext);
REPLACE(make, AudioComponentInstanceNew);
REPLACE(set, AudioUnitSetProperty);
REPLACE(get, AudioUnitGetProperty);
REPLACE(prepare, AudioUnitInitialize);
REPLACE(forget, AudioUnitUninitialize);
REPLACE(start, AudioOutputUnitStart);
REPLACE(stop, AudioOutputUnitStop);
REPLACE(end, AudioComponentInstanceDispose);
}

void startSound(unsigned long long id) {
    AudioStreamBasicDescription input;
    {
        std::lock_guard<std::mutex> lock(guard);
        if (!output) return;
        input = source;
    }
    auto file = [NSString stringWithFormat:@"shot-%llu.wav", id];
    auto url = [NSURL fileURLWithPath:[NSHomeDirectory() stringByAppendingPathComponent:file]];
    AudioStreamBasicDescription pcm = {input.mSampleRate, kAudioFormatLinearPCM,
        kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked, 4, 1, 4, 2, 16, 0};
    ExtAudioFileRef wav = nullptr;
    if (ExtAudioFileCreateWithURL((CFURLRef)url, kAudioFileWAVEType, &pcm, nullptr, 0, &wav)) return;
    // Allocate the async writer's buffers here, before the first audio callback.
    if (ExtAudioFileSetProperty(wav, kExtAudioFileProperty_ClientDataFormat, sizeof(input), &input) ||
        ExtAudioFileWriteAsync(wav, 0, nullptr)) {
        ExtAudioFileDispose(wav);
        return;
    }
    std::lock_guard<std::mutex> lock(guard);
    auto &mix = mixes[id];
    mix.file = wav;
    mix.rate = input.mSampleRate;
    recording = true;
}

bool endSound(unsigned long long id, uint64_t durationMs) {
    std::unique_lock<std::mutex> lock(guard);
    auto it = mixes.find(id);
    if (it == mixes.end()) return false;
    auto mix = it->second;
    mixes.erase(it);
    recording = !mixes.empty();
    lock.unlock();
    if (ExtAudioFileDispose(mix.file) || !mix.first || mix.failed) return false;
    auto file = [NSString stringWithFormat:@"shot-%llu.wav", id];
    auto path = [NSHomeDirectory() stringByAppendingPathComponent:file];
    // The last picture stays for one interval. Extend the PCM with silence without
    // blocking Metal for that interval or mixing synchronous and async writes.
    uint64_t frames = durationMs * mix.rate / 1000;
    if (frames > mix.frames) {
        AudioFileID wav;
        if (AudioFileOpenURL((CFURLRef)[NSURL fileURLWithPath:path], kAudioFileReadWritePermission, 0, &wav))
            return false;
        UInt32 silence = 0, size = sizeof(silence); // one stereo frame of 16-bit PCM
        auto error = AudioFileWriteBytes(wav, false, (frames - 1) * size, &size, &silence);
        if (AudioFileClose(wav) || error || size != sizeof(silence)) return false;
    }
    return timestamp(path, mix.first);
}
