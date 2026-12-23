// Only invoked on blocking workers. Neither private keys nor chat text cross this ABI.
#import <TargetConditionals.h>
#if TARGET_OS_IOS
#import <AVFoundation/AVFoundation.h>
#import <LocalAuthentication/LocalAuthentication.h>
#import <UIKit/UIKit.h>
#import <UserNotifications/UserNotifications.h>
#import <stdatomic.h>

static atomic_bool verified;
static atomic_uint generation;
static atomic_uint recordingTicket;
static AVAudioEngine *engine;
static NSMutableData *clip;
static unsigned sampleRate;
static NSObject *captureLock;

// Engine transitions are serialized on main. The tap keeps at most 30 seconds in RAM.
static void stopEngine(void) {
    if (!engine) return;
    [engine stop];
    [engine.inputNode removeTapOnBus:0];
    engine = nil;
    AVAudioSession *session = AVAudioSession.sharedInstance;
    [session setActive:NO withOptions:AVAudioSessionSetActiveOptionNotifyOthersOnDeactivation error:nil];
    [session setCategory:AVAudioSessionCategoryPlayback error:nil];
}

static void discard(void) {
    atomic_fetch_add(&recordingTicket, 1);
    stopEngine();
    @synchronized (captureLock) { clip = nil; }
}

void nabla_observe(void) {
    captureLock = [NSObject new];
    NSNotificationCenter *center = NSNotificationCenter.defaultCenter;
    [center addObserverForName:UIApplicationDidEnterBackgroundNotification object:nil
        queue:NSOperationQueue.mainQueue usingBlock:^(NSNotification *note) {
            atomic_fetch_add(&generation, 1);
            atomic_store(&verified, false);
            discard();
        }];
    [center addObserverForName:AVAudioSessionInterruptionNotification object:nil
        queue:NSOperationQueue.mainQueue usingBlock:^(NSNotification *note) {
            if ([note.userInfo[AVAudioSessionInterruptionTypeKey] integerValue] == AVAudioSessionInterruptionTypeBegan) discard();
        }];
}

bool nabla_verified(void) { return atomic_load(&verified); }

// Operation 0: device owner authentication; 1: notification consent; 2: microphone.
bool nabla_request(unsigned operation) {
    @autoreleasepool {
        unsigned start = atomic_load(&generation);
        dispatch_semaphore_t done = dispatch_semaphore_create(0);
        __block BOOL granted = NO;
        void (^reply)(BOOL, NSError *) = ^(BOOL ok, NSError *error) {
            granted = ok;
            dispatch_semaphore_signal(done);
        };
        LAContext *context = [LAContext new];
        if (operation == 0) {
            if (![context canEvaluatePolicy:LAPolicyDeviceOwnerAuthentication error:nil]) return false;
            [context evaluatePolicy:LAPolicyDeviceOwnerAuthentication localizedReason:@"Unlock Nabla" reply:reply];
        } else if (operation == 1) {
            [UNUserNotificationCenter.currentNotificationCenter requestAuthorizationWithOptions:UNAuthorizationOptionAlert | UNAuthorizationOptionSound completionHandler:reply];
        } else {
            [AVAudioSession.sharedInstance requestRecordPermission:^(BOOL ok) { reply(ok, nil); }];
        }
        if (dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 60 * NSEC_PER_SEC))) {
            [context invalidate];
            return false;
        }
        if (!granted || start != atomic_load(&generation)) return false;
        if (operation == 0) {
            dispatch_sync(dispatch_get_main_queue(), ^{
                atomic_store(&verified, start == atomic_load(&generation) && UIApplication.sharedApplication.applicationState != UIApplicationStateBackground);
            });
            return nabla_verified();
        }
        return true;
    }
}

bool nabla_notice(unsigned language) {
    @autoreleasepool {
        UNMutableNotificationContent *content = [UNMutableNotificationContent new];
        content.title = @"Nabla";
        BOOL es = language == 1 || (language == 0 && [NSLocale.preferredLanguages.firstObject hasPrefix:@"es"]);
        content.body = es ? @"La respuesta está lista." : @"Your reply is ready.";
        content.sound = UNNotificationSound.defaultSound;
        UNNotificationRequest *request = [UNNotificationRequest requestWithIdentifier:@"nabla-turn" content:content trigger:nil];
        dispatch_semaphore_t done = dispatch_semaphore_create(0);
        __block BOOL sent = NO;
        [UNUserNotificationCenter.currentNotificationCenter addNotificationRequest:request withCompletionHandler:^(NSError *err) {
            sent = (err == nil);
            dispatch_semaphore_signal(done);
        }];
        return !dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC)) && sent;
    }
}

bool nabla_record(void) {
    unsigned ticket = atomic_load(&recordingTicket);
    if (!nabla_request(2)) return false;
    __block BOOL ok = NO;
    dispatch_sync(dispatch_get_main_queue(), ^{
        if (ticket != atomic_load(&recordingTicket) || engine || UIApplication.sharedApplication.applicationState == UIApplicationStateBackground) return;
        AVAudioSession *session = AVAudioSession.sharedInstance;
        if (![session setCategory:AVAudioSessionCategoryPlayAndRecord withOptions:AVAudioSessionCategoryOptionDefaultToSpeaker error:nil] || ![session setActive:YES error:nil]) return;
        AVAudioEngine *next = [AVAudioEngine new];
        AVAudioFormat *format = [next.inputNode outputFormatForBus:0];
        if (!format.channelCount || format.commonFormat != AVAudioPCMFormatFloat32 || format.isInterleaved || format.sampleRate < 8000 || format.sampleRate > 96000) {
            [session setActive:NO error:nil];
            return;
        }
        engine = next;
        sampleRate = (unsigned)format.sampleRate;
        NSMutableData *samples = [NSMutableData dataWithCapacity:30 * sampleRate * sizeof(float)];
        @synchronized (captureLock) { clip = samples; }
        [next.inputNode installTapOnBus:0 bufferSize:2048 format:format block:^(AVAudioPCMBuffer *buffer, AVAudioTime *time) {
            @synchronized (captureLock) {
                if (clip != samples || !buffer.floatChannelData) return;
                NSUInteger left = 30 * sampleRate * sizeof(float) - samples.length;
                [samples appendBytes:buffer.floatChannelData[0] length:MIN(left,buffer.frameLength * sizeof(float))];
            }
        }];
        ok = [next startAndReturnError:nil];
        if (!ok) discard();
        else dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 30 * NSEC_PER_SEC), dispatch_get_main_queue(), ^{
            if (ticket == atomic_load(&recordingTicket)) stopEngine();
        });
    });
    return ok;
}

void nabla_cancel(void) { dispatch_sync(dispatch_get_main_queue(), ^{ discard(); }); }

// Copy once, synchronously, into a Rust-owned buffer; never retain its pointer.
unsigned nabla_finish(float *dst, unsigned capacity, unsigned *rate) {
    __block unsigned n = 0;
    dispatch_sync(dispatch_get_main_queue(), ^{
        // Invalidate this clip's timer before another recording can start.
        atomic_fetch_add(&recordingTicket, 1);
        stopEngine();
        @synchronized (captureLock) {
            n = (unsigned)MIN(clip.length / sizeof(float), capacity);
            if (n) memcpy(dst, clip.bytes, n * sizeof(float));
            *rate = sampleRate;
            clip = nil;
        }
    });
    return n;
}
#endif
