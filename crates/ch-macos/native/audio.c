// 向轻码虚拟麦克风驱动写入 PCM，并查询“轻码”输入设备是否正被其他应用读取。
//
// HAL 输出单元绑定到驱动的隐藏输出设备，
// 实时回调只从无锁环形缓冲里取样本，缓冲空了就输出静音。

#include <AudioToolbox/AudioToolbox.h>
#include <CoreAudio/CoreAudio.h>
#include <CoreFoundation/CoreFoundation.h>
#include <sched.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#include "ring.h"

// 一次回调最多要的帧数。
#define CH_MAX_FRAMES 4096u
#define CH_SAMPLE_RATE 48000.0

// 没有找到设备时的返回值；其余非零返回值是 CoreAudio 的状态码。
#define CH_NO_DEVICE 1

struct ChSink {
    AudioUnit unit;
    int initialized;
    int running;
    struct ChRing ring;
    // 回调里先把单声道样本读到这里，再复制到左右声道。
    int16_t mono[CH_MAX_FRAMES];
    _Atomic uint64_t callbacks;
    _Atomic uint64_t underruns;
    // 正在执行的回调数；停止后等它归零再释放内存。
    _Atomic int32_t active;
};

static OSStatus ch_device_for_uid(const char *uid, AudioDeviceID *device) {
    *device = kAudioObjectUnknown;
    CFStringRef string = CFStringCreateWithCString(NULL, uid, kCFStringEncodingUTF8);
    if (string == NULL) {
        return kAudio_ParamError;
    }
    AudioObjectPropertyAddress address = {
        kAudioHardwarePropertyTranslateUIDToDevice,
        kAudioObjectPropertyScopeGlobal,
        kAudioObjectPropertyElementMain,
    };
    UInt32 size = sizeof(*device);
    // 隐藏设备不在设备列表里，只能按 UID 翻译。
    OSStatus status = AudioObjectGetPropertyData(kAudioObjectSystemObject, &address,
                                                 sizeof(string), &string, &size, device);
    CFRelease(string);
    return status;
}

static OSStatus ch_render(void *context, AudioUnitRenderActionFlags *flags,
                          const AudioTimeStamp *timestamp, UInt32 bus, UInt32 frames,
                          AudioBufferList *io) {
    (void)flags;
    (void)timestamp;
    (void)bus;
    struct ChSink *sink = context;
    atomic_fetch_add_explicit(&sink->active, 1, memory_order_acquire);
    OSStatus status = noErr;
    if (io == NULL || io->mNumberBuffers != 1 || io->mBuffers[0].mData == NULL
        || frames > CH_MAX_FRAMES || io->mBuffers[0].mDataByteSize < frames * 4u) {
        if (io != NULL) {
            for (UInt32 index = 0; index < io->mNumberBuffers; index++) {
                if (io->mBuffers[index].mData != NULL) {
                    memset(io->mBuffers[index].mData, 0, io->mBuffers[index].mDataByteSize);
                }
            }
        }
        atomic_fetch_add_explicit(&sink->underruns, 1, memory_order_relaxed);
        status = kAudio_ParamError;
    } else {
        int16_t *output = io->mBuffers[0].mData;
        uint32_t taken = ch_ring_read(&sink->ring, sink->mono, frames);
        for (uint32_t index = 0; index < taken; index++) {
            output[index * 2] = sink->mono[index];
            output[index * 2 + 1] = sink->mono[index];
        }
        memset(output + taken * 2, 0, (size_t)(frames - taken) * 4u);
        if (taken < frames) {
            atomic_fetch_add_explicit(&sink->underruns, 1, memory_order_relaxed);
        }
    }
    atomic_fetch_add_explicit(&sink->callbacks, 1, memory_order_relaxed);
    atomic_fetch_sub_explicit(&sink->active, 1, memory_order_release);
    return status;
}

static OSStatus ch_set(AudioUnit unit, AudioUnitPropertyID property, AudioUnitScope scope,
                       AudioUnitElement element, const void *value, UInt32 size) {
    return AudioUnitSetProperty(unit, property, scope, element, value, size);
}

void ch_sink_close(struct ChSink *sink);

// 把驱动设备输入、输出两侧的主音量恢复为 1.0 并取消静音。
//
// 系统升级后实测过音量被改成 0.6 并被持久化，虚拟麦克风的电平因此接近静音。
// 设备没有某项控制时跳过；改不成功不算失败，音量偏低时虚拟麦克风仍然可用。
static void ch_restore_unity_gain(AudioDeviceID device) {
    const AudioObjectPropertyScope scopes[] = {kAudioObjectPropertyScopeOutput,
                                               kAudioObjectPropertyScopeInput};
    for (int index = 0; index < 2; index++) {
        AudioObjectPropertyAddress volume = {kAudioDevicePropertyVolumeScalar, scopes[index],
                                             kAudioObjectPropertyElementMain};
        Float32 level = 0;
        UInt32 size = sizeof(level);
        if (AudioObjectHasProperty(device, &volume)
            && AudioObjectGetPropertyData(device, &volume, 0, NULL, &size, &level) == noErr
            && level != 1.0f) {
            level = 1.0f;
            AudioObjectSetPropertyData(device, &volume, 0, NULL, sizeof(level), &level);
        }
        AudioObjectPropertyAddress mute = {kAudioDevicePropertyMute, scopes[index],
                                           kAudioObjectPropertyElementMain};
        UInt32 muted = 0;
        size = sizeof(muted);
        if (AudioObjectHasProperty(device, &mute)
            && AudioObjectGetPropertyData(device, &mute, 0, NULL, &size, &muted) == noErr
            && muted != 0) {
            muted = 0;
            AudioObjectSetPropertyData(device, &mute, 0, NULL, sizeof(muted), &muted);
        }
    }
}

/// 打开指向 `device_uid` 的输出单元，尚未开始播放。
///
/// 返回 0 表示成功并把句柄写进 `out`；返回 CH_NO_DEVICE 表示系统里没有这个设备；
/// 其余为 CoreAudio 的状态码，`stage` 写入出错的步骤(1 起)。
int32_t ch_sink_open(const char *device_uid, struct ChSink **out, int32_t *stage) {
    *out = NULL;
    *stage = 1;
    AudioDeviceID device = kAudioObjectUnknown;
    OSStatus status = ch_device_for_uid(device_uid, &device);
    if (status != noErr) {
        return status;
    }
    if (device == kAudioObjectUnknown) {
        return CH_NO_DEVICE;
    }
    ch_restore_unity_gain(device);

    *stage = 2;
    AudioComponentDescription description = {
        kAudioUnitType_Output, kAudioUnitSubType_HALOutput, kAudioUnitManufacturer_Apple, 0, 0,
    };
    AudioComponent component = AudioComponentFindNext(NULL, &description);
    if (component == NULL) {
        return kAudio_MemFullError;
    }
    struct ChSink *sink = calloc(1, sizeof(*sink));
    if (sink == NULL) {
        return kAudio_MemFullError;
    }
    if (!ch_ring_init(&sink->ring)) {
        free(sink);
        return kAudio_MemFullError;
    }
    status = AudioComponentInstanceNew(component, &sink->unit);
    if (status != noErr) {
        sink->unit = NULL;
        ch_sink_close(sink);
        return status;
    }

    UInt32 enable_output = 1;
    UInt32 disable_input = 0;
    UInt32 max_frames = CH_MAX_FRAMES;
    AudioStreamBasicDescription format = {
        .mSampleRate = CH_SAMPLE_RATE,
        .mFormatID = kAudioFormatLinearPCM,
        .mFormatFlags = kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked,
        .mBytesPerPacket = 4,
        .mFramesPerPacket = 1,
        .mBytesPerFrame = 4,
        .mChannelsPerFrame = 2,
        .mBitsPerChannel = 16,
    };
    AURenderCallbackStruct callback = {ch_render, sink};

    *stage = 3;
    status = ch_set(sink->unit, kAudioOutputUnitProperty_EnableIO, kAudioUnitScope_Output, 0,
                    &enable_output, sizeof(enable_output));
    if (status == noErr) {
        *stage = 4;
        status = ch_set(sink->unit, kAudioOutputUnitProperty_EnableIO, kAudioUnitScope_Input, 1,
                        &disable_input, sizeof(disable_input));
    }
    if (status == noErr) {
        *stage = 5;
        status = ch_set(sink->unit, kAudioOutputUnitProperty_CurrentDevice, kAudioUnitScope_Global,
                        0, &device, sizeof(device));
    }
    if (status == noErr) {
        *stage = 6;
        status = ch_set(sink->unit, kAudioUnitProperty_MaximumFramesPerSlice,
                        kAudioUnitScope_Global, 0, &max_frames, sizeof(max_frames));
    }
    if (status == noErr) {
        *stage = 7;
        status = ch_set(sink->unit, kAudioUnitProperty_StreamFormat, kAudioUnitScope_Input, 0,
                        &format, sizeof(format));
    }
    if (status == noErr) {
        *stage = 8;
        status = ch_set(sink->unit, kAudioUnitProperty_SetRenderCallback, kAudioUnitScope_Input, 0,
                        &callback, sizeof(callback));
    }
    if (status == noErr) {
        *stage = 9;
        status = AudioUnitInitialize(sink->unit);
    }
    if (status != noErr) {
        ch_sink_close(sink);
        return status;
    }
    sink->initialized = 1;
    *stage = 0;
    *out = sink;
    return 0;
}

/// 开始播放。已经在播放时什么都不做。返回 CoreAudio 的状态码。
int32_t ch_sink_start(struct ChSink *sink) {
    if (sink->running) {
        return 0;
    }
    OSStatus status = AudioOutputUnitStart(sink->unit);
    if (status == noErr) {
        sink->running = 1;
    }
    return status;
}

/// 停止播放，并等正在执行的回调结束。
void ch_sink_stop(struct ChSink *sink) {
    if (sink->running) {
        AudioOutputUnitStop(sink->unit);
        sink->running = 0;
    }
    while (atomic_load_explicit(&sink->active, memory_order_acquire) != 0) {
        sched_yield();
    }
}

/// 写入单声道样本，返回写入的个数。待播超过 1 秒时保留最新的样本。只能有一个写入方。
uint32_t ch_sink_write(struct ChSink *sink, const int16_t *samples, uint32_t count) {
    return ch_ring_write(&sink->ring, samples, count);
}

/// 已写入但还没有被输出设备读走的样本数。
uint32_t ch_sink_buffered(const struct ChSink *sink) {
    return ch_ring_buffered(&sink->ring);
}

/// 丢掉待播的样本。由写入方调用，播放中也可以。
void ch_sink_clear(struct ChSink *sink) {
    ch_ring_clear(&sink->ring);
}

/// 回调被调用的次数和其中取不够样本的次数，用于诊断。
void ch_sink_counters(const struct ChSink *sink, uint64_t *callbacks, uint64_t *underruns) {
    *callbacks = atomic_load_explicit(&sink->callbacks, memory_order_relaxed);
    *underruns = atomic_load_explicit(&sink->underruns, memory_order_relaxed);
}

/// 停止并释放。
void ch_sink_close(struct ChSink *sink) {
    if (sink == NULL) {
        return;
    }
    if (sink->unit != NULL) {
        ch_sink_stop(sink);
        if (sink->initialized) {
            AudioUnitUninitialize(sink->unit);
        }
        AudioComponentInstanceDispose(sink->unit);
    }
    ch_ring_free(&sink->ring);
    free(sink);
}

// 读取、注册与移除必须使用同一个属性地址。
static const AudioObjectPropertyAddress ch_usage_address = {
    kAudioDevicePropertyDeviceIsRunningSomewhere,
    kAudioObjectPropertyScopeGlobal,
    kAudioObjectPropertyElementMain,
};

/// 读取已解析设备的全局占用状态，成功时将布尔值写入 in_use。
int32_t ch_input_running(AudioDeviceID device, int32_t *in_use) {
    UInt32 value = 0;
    UInt32 size = sizeof(value);
    OSStatus status = AudioObjectGetPropertyData(device, &ch_usage_address, 0, NULL, &size, &value);
    *in_use = value != 0;
    return status;
}

/// 是否有应用正在使用 `device_uid` 这个设备。
///
/// 返回 0 表示成功并把结果写进 `in_use`；返回 CH_NO_DEVICE 表示没有这个设备；其余为 CoreAudio 的状态码。
int32_t ch_device_in_use(const char *device_uid, int32_t *in_use) {
    *in_use = 0;
    AudioDeviceID device = kAudioObjectUnknown;
    OSStatus status = ch_device_for_uid(device_uid, &device);
    if (status != noErr) {
        return status;
    }
    if (device == kAudioObjectUnknown) {
        return CH_NO_DEVICE;
    }
    return ch_input_running(device, in_use);
}

/// 按 UID 注册占用通知，成功返回 0 并保留设备编号供读取和移除。token 只作标识，不解引用。
int32_t ch_input_listen(const char *uid, AudioObjectPropertyListenerProc listener,
                        uintptr_t token, AudioDeviceID *device) {
    OSStatus status = ch_device_for_uid(uid, device);
    if (status != noErr) {
        return status;
    }
    if (*device == kAudioObjectUnknown) {
        return CH_NO_DEVICE;
    }
    return AudioObjectAddPropertyListener(*device, &ch_usage_address, listener, (void *)token);
}

/// 撤销同一设备和注册编号的监听。Rust 端已先停止转发此编号的通知。
void ch_input_unlisten(AudioDeviceID device, AudioObjectPropertyListenerProc listener,
                       uintptr_t token) {
    AudioObjectRemovePropertyListener(device, &ch_usage_address, listener, (void *)token);
}
