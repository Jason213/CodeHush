// iPhone 的麦克风采集：把输入转成 48 kHz 单声道 16 位，每凑满 480 个样本(10 毫秒)回调一次。
// 每次采集新建引擎，停止后丢弃，不复用。
#import <AVFoundation/AVFoundation.h>
#import <UIKit/UIKit.h>
#import <stdatomic.h>
#import <stdbool.h>

#define CH_FRAME_SAMPLES 480

typedef void (*ChFrameCallback)(const int16_t *samples, void *context);

static AVAudioEngine *engine;
// 每开始或停止一次加一：上一次采集迟到的回调靠它认出来并丢掉。
static _Atomic uint64_t generation;

/// 麦克风权限：0 还没有问过，1 已允许，2 已拒绝。
int ch_mic_permission(void) {
    switch (AVAudioSession.sharedInstance.recordPermission) {
        case AVAudioSessionRecordPermissionGranted: return 1;
        case AVAudioSessionRecordPermissionDenied: return 2;
        default: return 0;
    }
}

/// 让系统弹出麦克风的授权框。
void ch_mic_request_permission(void) {
    [AVAudioSession.sharedInstance requestRecordPermission:^(BOOL granted) {
        (void)granted;
    }];
}

/// 打开或关闭屏幕常亮。持续收音只在前台进行，屏幕一锁就会中断。
void ch_keep_awake(bool on) {
    dispatch_async(dispatch_get_main_queue(), ^{
        UIApplication.sharedApplication.idleTimerDisabled = on;
    });
}

/// 停止采集并释放音频会话。没有在采集时什么都不做。
void ch_mic_stop(void) {
    atomic_fetch_add(&generation, 1);
    AVAudioEngine *running = engine;
    engine = nil;
    if (running == nil) return;
    [running.inputNode removeTapOnBus:0];
    [running stop];
    [AVAudioSession.sharedInstance setActive:NO
                                 withOptions:AVAudioSessionSetActiveOptionNotifyOthersOnDeactivation
                                       error:nil];
}

/// 开始采集。成功返回 true，之后每 10 毫秒在音频队列上调用一次 callback。
bool ch_mic_start(ChFrameCallback callback, void *context) {
    ch_mic_stop();
    AVAudioSession *session = AVAudioSession.sharedInstance;
    // 测量模式：不做系统的降噪和自动增益，原始信号交给轻声处理。
    if (![session setCategory:AVAudioSessionCategoryPlayAndRecord
                         mode:AVAudioSessionModeMeasurement
                      options:0
                        error:nil]) return false;
    [session setPreferredSampleRate:48000 error:nil];
    [session setPreferredIOBufferDuration:0.010 error:nil];
    if (![session setActive:YES error:nil]) return false;

    AVAudioEngine *starting = [[AVAudioEngine alloc] init];
    AVAudioInputNode *input = starting.inputNode;
    // 会话激活之后再读格式，否则读到的可能是上一次的。
    AVAudioFormat *source = [input outputFormatForBus:0];
    AVAudioFormat *target = [[AVAudioFormat alloc] initWithCommonFormat:AVAudioPCMFormatInt16
                                                             sampleRate:48000
                                                               channels:1
                                                            interleaved:YES];
    AVAudioConverter *converter = source.sampleRate > 0 && source.channelCount > 0
        ? [[AVAudioConverter alloc] initFromFormat:source toFormat:target]
        : nil;
    if (converter == nil) {
        [session setActive:NO error:nil];
        return false;
    }
    converter.primeMethod = AVAudioConverterPrimeMethod_None;
    // 输入接到音量为零的混音器上，引擎才有一条完整的渲染路径；只装 tap 在真机上可能不出数据。
    [starting connect:input to:starting.mainMixerNode format:source];
    starting.mainMixerNode.outputVolume = 0;

    uint64_t mine = atomic_fetch_add(&generation, 1) + 1;
    // 凑帧用的缓冲放在堆上，由 tap 的块持有：块里不能引用栈上的数组。
    NSMutableData *frame = [NSMutableData dataWithLength:CH_FRAME_SAMPLES * sizeof(int16_t)];
    __block int filled = 0;
    double ratio = 48000.0 / source.sampleRate;
    [input installTapOnBus:0 bufferSize:1024 format:source block:^(AVAudioPCMBuffer *buffer, AVAudioTime *when) {
        (void)when;
        if (atomic_load(&generation) != mine) return;
        AVAudioFrameCount capacity = (AVAudioFrameCount)(buffer.frameLength * ratio) + 32;
        AVAudioPCMBuffer *converted = [[AVAudioPCMBuffer alloc] initWithPCMFormat:target frameCapacity:capacity];
        __block BOOL supplied = NO;
        // 每次只供这一块输入，然后告诉转换器“暂时没有了”，跨块的余量由它自己留着。
        [converter convertToBuffer:converted error:nil withInputFromBlock:^AVAudioBuffer *(AVAudioPacketCount count, AVAudioConverterInputStatus *status) {
            (void)count;
            if (supplied) {
                *status = AVAudioConverterInputStatus_NoDataNow;
                return nil;
            }
            supplied = YES;
            *status = AVAudioConverterInputStatus_HaveData;
            return buffer;
        }];
        const int16_t *samples = converted.int16ChannelData[0];
        int16_t *pending = frame.mutableBytes;
        for (AVAudioFrameCount index = 0; index < converted.frameLength; index++) {
            pending[filled++] = samples[index];
            if (filled == CH_FRAME_SAMPLES) {
                filled = 0;
                if (atomic_load(&generation) == mine) callback(pending, context);
            }
        }
    }];
    [starting prepare];
    if (![starting startAndReturnError:nil]) {
        [input removeTapOnBus:0];
        [session setActive:NO error:nil];
        atomic_fetch_add(&generation, 1);
        return false;
    }
    engine = starting;
    return true;
}
