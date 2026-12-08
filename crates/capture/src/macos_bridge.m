#import <AppKit/AppKit.h>
#import <ApplicationServices/ApplicationServices.h>
#import <CoreFoundation/CoreFoundation.h>
#import <CoreGraphics/CoreGraphics.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <Foundation/Foundation.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <mach/mach.h>

#include <errno.h>
#include <math.h>
#include <pthread.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/time.h>

typedef struct {
    uint32_t display_id;
    int32_t x;
    int32_t y;
    uint32_t logical_w;
    uint32_t logical_h;
    uint32_t pixel_w;
    uint32_t pixel_h;
    bool is_primary;
} ADMacDisplayInfo;

// ---------------------------------------------------------------------------
// Display enumeration
// ---------------------------------------------------------------------------

size_t ad_mac_enumerate_displays(ADMacDisplayInfo *out_list, size_t max_count) {
    @autoreleasepool {
        if (!out_list || max_count == 0) {
            return 0;
        }
        CGDirectDisplayID ids[32];
        uint32_t count = 0;
        if (CGGetActiveDisplayList(32, ids, &count) != kCGErrorSuccess || count == 0) {
            return 0;
        }
        CGDirectDisplayID main_id = CGMainDisplayID();
        // Put primary display at index 0 to match Windows monitor index 0 convention.
        for (uint32_t i = 0; i < count; i++) {
            if (ids[i] == main_id && i != 0) {
                CGDirectDisplayID tmp = ids[0];
                ids[0] = ids[i];
                ids[i] = tmp;
                break;
            }
        }
        size_t n = count < max_count ? count : max_count;
        for (size_t i = 0; i < n; i++) {
            CGDirectDisplayID did = ids[i];
            CGRect bounds = CGDisplayBounds(did);
            uint32_t lw = (uint32_t)llround(bounds.size.width);
            uint32_t lh = (uint32_t)llround(bounds.size.height);
            uint32_t pw = lw;
            uint32_t ph = lh;
            CGDisplayModeRef mode = CGDisplayCopyDisplayMode(did);
            if (mode) {
                size_t mpw = CGDisplayModeGetPixelWidth(mode);
                size_t mph = CGDisplayModeGetPixelHeight(mode);
                if (mpw > 0 && mph > 0) {
                    pw = (uint32_t)mpw;
                    ph = (uint32_t)mph;
                }
                CGDisplayModeRelease(mode);
            }
            out_list[i].display_id = (uint32_t)did;
            out_list[i].x = (int32_t)llround(bounds.origin.x);
            out_list[i].y = (int32_t)llround(bounds.origin.y);
            out_list[i].logical_w = lw > 0 ? lw : 640;
            out_list[i].logical_h = lh > 0 ? lh : 360;
            out_list[i].pixel_w = pw > 0 ? pw : out_list[i].logical_w;
            out_list[i].pixel_h = ph > 0 ? ph : out_list[i].logical_h;
            out_list[i].is_primary = (did == main_id);
        }
        return n;
    }
}

// ---------------------------------------------------------------------------
// ScreenCaptureKit stream capture
// ---------------------------------------------------------------------------

@class ADSCStreamDelegate;

typedef struct {
    SCStream *stream;
    ADSCStreamDelegate *delegate;
    dispatch_queue_t queue;
    pthread_mutex_t lock;
    pthread_cond_t cond;
    uint8_t *buf;
    size_t buf_cap;
    uint32_t width;
    uint32_t height;
    uint64_t frame_seq;
    bool stopped;
} ADMacCapturer;

@interface ADSCStreamDelegate : NSObject <SCStreamOutput, SCStreamDelegate>
@property (nonatomic, assign) ADMacCapturer *ctx;
@end

@implementation ADSCStreamDelegate

- (void)stream:(SCStream *)stream
    didOutputSampleBuffer:(CMSampleBufferRef)sampleBuffer
                   ofType:(SCStreamOutputType)type {
    (void)stream;
    if (type != SCStreamOutputTypeScreen || !sampleBuffer || !CMSampleBufferIsValid(sampleBuffer)) {
        return;
    }
    ADMacCapturer *ctx = self.ctx;
    if (!ctx) {
        return;
    }

    CFArrayRef attachments = CMSampleBufferGetSampleAttachmentsArray(sampleBuffer, false);
    if (attachments && CFArrayGetCount(attachments) > 0) {
        NSDictionary *att = (__bridge NSDictionary *)CFArrayGetValueAtIndex(attachments, 0);
        NSNumber *statusNum = att[SCStreamFrameInfoStatus];
        if (statusNum && statusNum.integerValue != SCFrameStatusComplete) {
            return;
        }
    }

    CVImageBufferRef pb = CMSampleBufferGetImageBuffer(sampleBuffer);
    if (!pb) {
        return;
    }
    if (CVPixelBufferLockBaseAddress(pb, kCVPixelBufferLock_ReadOnly) != kCVReturnSuccess) {
        return;
    }

    size_t w = CVPixelBufferGetWidth(pb);
    size_t h = CVPixelBufferGetHeight(pb);
    size_t bpr = CVPixelBufferGetBytesPerRow(pb);
    const uint8_t *src = (const uint8_t *)CVPixelBufferGetBaseAddress(pb);

    if (src && w > 0 && h > 0) {
        size_t row_bytes = w * 4;
        size_t needed = row_bytes * h;

        pthread_mutex_lock(&ctx->lock);
        if (!ctx->stopped) {
            if (ctx->buf_cap < needed) {
                uint8_t *new_buf = (uint8_t *)realloc(ctx->buf, needed);
                if (new_buf) {
                    ctx->buf = new_buf;
                    ctx->buf_cap = needed;
                }
            }
            if (ctx->buf && ctx->buf_cap >= needed) {
                if (bpr == row_bytes) {
                    memcpy(ctx->buf, src, needed);
                } else {
                    for (size_t y = 0; y < h; y++) {
                        memcpy(ctx->buf + y * row_bytes, src + y * bpr, row_bytes);
                    }
                }
                ctx->width = (uint32_t)w;
                ctx->height = (uint32_t)h;
                ctx->frame_seq += 1;
                pthread_cond_broadcast(&ctx->cond);
            }
        }
        pthread_mutex_unlock(&ctx->lock);
    }

    CVPixelBufferUnlockBaseAddress(pb, kCVPixelBufferLock_ReadOnly);
}

- (void)stream:(SCStream *)stream didStopWithError:(NSError *)error {
    (void)stream;
    (void)error;
    ADMacCapturer *ctx = self.ctx;
    if (!ctx) {
        return;
    }
    pthread_mutex_lock(&ctx->lock);
    ctx->stopped = true;
    pthread_cond_broadcast(&ctx->cond);
    pthread_mutex_unlock(&ctx->lock);
}

@end

static SCShareableContent *ad_fetch_shareable_content(void) {
    __block SCShareableContent *result = nil;
    dispatch_semaphore_t sem = dispatch_semaphore_create(0);
    [SCShareableContent getShareableContentExcludingDesktopWindows:NO
                                              onScreenWindowsOnly:YES
                                                completionHandler:^(SCShareableContent *content, NSError *err) {
        if (!err && content) {
            result = content;
        }
        dispatch_semaphore_signal(sem);
    }];
    dispatch_time_t deadline = dispatch_time(DISPATCH_TIME_NOW, (int64_t)(3 * NSEC_PER_SEC));
    if (dispatch_semaphore_wait(sem, deadline) != 0) {
        return nil;
    }
    return result;
}

static SCDisplay *ad_pick_sc_display(SCShareableContent *content, uint32_t display_id) {
    if (!content || content.displays.count == 0) {
        return nil;
    }
    for (SCDisplay *d in content.displays) {
        if ((uint32_t)d.displayID == display_id) {
            return d;
        }
    }
    return content.displays.firstObject;
}

static SCStreamConfiguration *ad_build_stream_config(uint32_t display_id, SCDisplay *sc_disp) {
    SCStreamConfiguration *cfg = [[SCStreamConfiguration alloc] init];
    ADMacDisplayInfo infos[32];
    size_t n = ad_mac_enumerate_displays(infos, 32);
    uint32_t w = (uint32_t)sc_disp.width;
    uint32_t h = (uint32_t)sc_disp.height;
    for (size_t i = 0; i < n; i++) {
        if (infos[i].display_id == display_id || infos[i].display_id == (uint32_t)sc_disp.displayID) {
            if (infos[i].pixel_w <= 2560 && infos[i].pixel_h <= 1600) {
                w = infos[i].pixel_w;
                h = infos[i].pixel_h;
            } else {
                w = infos[i].logical_w;
                h = infos[i].logical_h;
            }
            break;
        }
    }
    w = (w & ~1u);
    h = (h & ~1u);
    if (w < 2) w = 640;
    if (h < 2) h = 360;

    cfg.width = w;
    cfg.height = h;
    cfg.pixelFormat = kCVPixelFormatType_32BGRA;
    cfg.minimumFrameInterval = CMTimeMake(1, 60);
    cfg.queueDepth = 3;
    cfg.showsCursor = NO;
    return cfg;
}

void *ad_mac_capturer_create(uint32_t display_id) {
    @autoreleasepool {
        if (!CGPreflightScreenCaptureAccess()) {
            return NULL;
        }
        SCShareableContent *content = ad_fetch_shareable_content();
        SCDisplay *sc_disp = ad_pick_sc_display(content, display_id);
        if (!sc_disp) {
            return NULL;
        }

        SCContentFilter *filter = [[SCContentFilter alloc] initWithDisplay:sc_disp excludingWindows:@[]];
        SCStreamConfiguration *cfg = ad_build_stream_config(display_id, sc_disp);

        ADMacCapturer *ctx = (ADMacCapturer *)calloc(1, sizeof(ADMacCapturer));
        if (!ctx) {
            return NULL;
        }
        pthread_mutex_init(&ctx->lock, NULL);
        pthread_cond_init(&ctx->cond, NULL);
        ctx->queue = dispatch_queue_create("com.exalink.agentdesk.capture", DISPATCH_QUEUE_SERIAL);

        ADSCStreamDelegate *delegate = [[ADSCStreamDelegate alloc] init];
        delegate.ctx = ctx;
        ctx->delegate = delegate;

        SCStream *stream = [[SCStream alloc] initWithFilter:filter configuration:cfg delegate:delegate];
        if (!stream) {
            delegate.ctx = NULL;
            pthread_cond_destroy(&ctx->cond);
            pthread_mutex_destroy(&ctx->lock);
            free(ctx);
            return NULL;
        }

        NSError *add_err = nil;
        BOOL added = [stream addStreamOutput:delegate
                                        type:SCStreamOutputTypeScreen
                          sampleHandlerQueue:ctx->queue
                                       error:&add_err];
        if (!added || add_err) {
            delegate.ctx = NULL;
            pthread_cond_destroy(&ctx->cond);
            pthread_mutex_destroy(&ctx->lock);
            free(ctx);
            return NULL;
        }

        __block BOOL started = NO;
        dispatch_semaphore_t sem = dispatch_semaphore_create(0);
        [stream startCaptureWithCompletionHandler:^(NSError *err) {
            started = (err == nil);
            dispatch_semaphore_signal(sem);
        }];
        dispatch_time_t deadline = dispatch_time(DISPATCH_TIME_NOW, (int64_t)(3 * NSEC_PER_SEC));
        if (dispatch_semaphore_wait(sem, deadline) != 0 || !started) {
            delegate.ctx = NULL;
            pthread_cond_destroy(&ctx->cond);
            pthread_mutex_destroy(&ctx->lock);
            free(ctx);
            return NULL;
        }

        ctx->stream = stream;
        return (void *)ctx;
    }
}

int32_t ad_mac_capturer_wait_frame(
    void *cap_ptr,
    uint32_t timeout_ms,
    uint64_t *last_seq,
    uint8_t *dst,
    size_t dst_cap,
    uint32_t *out_w,
    uint32_t *out_h,
    size_t *out_needed
) {
    ADMacCapturer *ctx = (ADMacCapturer *)cap_ptr;
    if (!ctx || !last_seq || !out_w || !out_h || !out_needed) {
        return -1;
    }

    pthread_mutex_lock(&ctx->lock);
    if (ctx->frame_seq == *last_seq && !ctx->stopped && timeout_ms > 0) {
        struct timeval tv;
        gettimeofday(&tv, NULL);
        uint64_t nsec = (uint64_t)tv.tv_usec * 1000ULL + (uint64_t)timeout_ms * 1000000ULL;
        struct timespec ts;
        ts.tv_sec = tv.tv_sec + (time_t)(nsec / 1000000000ULL);
        ts.tv_nsec = (long)(nsec % 1000000000ULL);
        while (ctx->frame_seq == *last_seq && !ctx->stopped) {
            int rc = pthread_cond_timedwait(&ctx->cond, &ctx->lock, &ts);
            if (rc == ETIMEDOUT) {
                break;
            }
        }
    }

    if (ctx->stopped) {
        pthread_mutex_unlock(&ctx->lock);
        return -1;
    }
    if (ctx->frame_seq == *last_seq || ctx->width == 0 || ctx->height == 0 || !ctx->buf) {
        pthread_mutex_unlock(&ctx->lock);
        return 0;
    }

    size_t needed = (size_t)ctx->width * (size_t)ctx->height * 4;
    *out_w = ctx->width;
    *out_h = ctx->height;
    *out_needed = needed;

    if (!dst || dst_cap < needed) {
        pthread_mutex_unlock(&ctx->lock);
        return 2;
    }

    memcpy(dst, ctx->buf, needed);
    *last_seq = ctx->frame_seq;
    pthread_mutex_unlock(&ctx->lock);
    return 1;
}

bool ad_mac_capturer_switch_display(void *cap_ptr, uint32_t display_id) {
    @autoreleasepool {
        ADMacCapturer *ctx = (ADMacCapturer *)cap_ptr;
        if (!ctx || !ctx->stream) {
            return false;
        }
        SCShareableContent *content = ad_fetch_shareable_content();
        SCDisplay *sc_disp = ad_pick_sc_display(content, display_id);
        if (!sc_disp) {
            return false;
        }
        SCContentFilter *filter = [[SCContentFilter alloc] initWithDisplay:sc_disp excludingWindows:@[]];
        SCStreamConfiguration *cfg = ad_build_stream_config(display_id, sc_disp);

        __block BOOL ok = NO;
        dispatch_semaphore_t sem = dispatch_semaphore_create(0);
        [ctx->stream updateContentFilter:filter completionHandler:^(NSError *err) {
            if (!err) {
                [ctx->stream updateConfiguration:cfg completionHandler:^(NSError *err2) {
                    ok = (err2 == nil);
                    dispatch_semaphore_signal(sem);
                }];
            } else {
                dispatch_semaphore_signal(sem);
            }
        }];
        dispatch_time_t deadline = dispatch_time(DISPATCH_TIME_NOW, (int64_t)(3 * NSEC_PER_SEC));
        if (dispatch_semaphore_wait(sem, deadline) != 0) {
            return false;
        }
        return ok ? true : false;
    }
}

void ad_mac_capturer_destroy(void *cap_ptr) {
    @autoreleasepool {
        ADMacCapturer *ctx = (ADMacCapturer *)cap_ptr;
        if (!ctx) {
            return;
        }
        if (ctx->stream) {
            dispatch_semaphore_t sem = dispatch_semaphore_create(0);
            [ctx->stream stopCaptureWithCompletionHandler:^(NSError *err) {
                (void)err;
                dispatch_semaphore_signal(sem);
            }];
            dispatch_time_t deadline = dispatch_time(DISPATCH_TIME_NOW, (int64_t)(1500 * NSEC_PER_MSEC));
            dispatch_semaphore_wait(sem, deadline);
        }

        pthread_mutex_lock(&ctx->lock);
        ctx->stopped = true;
        if (ctx->delegate) {
            ctx->delegate.ctx = NULL;
        }
        pthread_cond_broadcast(&ctx->cond);
        pthread_mutex_unlock(&ctx->lock);

        if (ctx->queue) {
            dispatch_sync(ctx->queue, ^{});
        }

        ctx->stream = nil;
        ctx->delegate = nil;
        ctx->queue = nil;
        free(ctx->buf);
        ctx->buf = NULL;
        pthread_cond_destroy(&ctx->cond);
        pthread_mutex_destroy(&ctx->lock);
        free(ctx);
    }
}

// ---------------------------------------------------------------------------
// Input injection (CGEventPost)
// ---------------------------------------------------------------------------

static pthread_mutex_t g_input_lock = PTHREAD_MUTEX_INITIALIZER;
static bool g_left_down = false;
static bool g_right_down = false;
static bool g_middle_down = false;
static double g_last_x = 0.0;
static double g_last_y = 0.0;
static bool g_has_pos = false;
static uint64_t g_last_click_ms = 0;
static double g_last_click_x = 0.0;
static double g_last_click_y = 0.0;
static int32_t g_last_click_btn = -1;
static int64_t g_click_count = 1;

static uint64_t now_ms_monotonic(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000ULL + (uint64_t)(ts.tv_nsec / 1000000ULL);
}

void ad_mac_mouse_move(double x, double y) {
    CGEventType ev_type = kCGEventMouseMoved;
    CGMouseButton btn = kCGMouseButtonLeft;
    pthread_mutex_lock(&g_input_lock);
    g_last_x = x;
    g_last_y = y;
    g_has_pos = true;
    if (g_left_down) {
        ev_type = kCGEventLeftMouseDragged;
        btn = kCGMouseButtonLeft;
    } else if (g_right_down) {
        ev_type = kCGEventRightMouseDragged;
        btn = kCGMouseButtonRight;
    } else if (g_middle_down) {
        ev_type = kCGEventOtherMouseDragged;
        btn = kCGMouseButtonCenter;
    }
    pthread_mutex_unlock(&g_input_lock);

    CGEventRef ev = CGEventCreateMouseEvent(NULL, ev_type, CGPointMake(x, y), btn);
    if (ev) {
        CGEventPost(kCGHIDEventTap, ev);
        CFRelease(ev);
    }
}

void ad_mac_mouse_button(int32_t button, bool pressed, double x, double y) {
    pthread_mutex_lock(&g_input_lock);
    if (!isnan(x) && !isnan(y)) {
        g_last_x = x;
        g_last_y = y;
        g_has_pos = true;
    } else if (!g_has_pos) {
        CGEventRef cur = CGEventCreate(NULL);
        if (cur) {
            CGPoint pt = CGEventGetLocation(cur);
            g_last_x = pt.x;
            g_last_y = pt.y;
            g_has_pos = true;
            CFRelease(cur);
        }
    }
    double px = g_last_x;
    double py = g_last_y;

    if (pressed) {
        uint64_t t = now_ms_monotonic();
        double dx = fabs(px - g_last_click_x);
        double dy = fabs(py - g_last_click_y);
        if (button == g_last_click_btn && (t - g_last_click_ms) <= 500 && dx <= 4.0 && dy <= 4.0) {
            g_click_count = g_click_count < 3 ? g_click_count + 1 : 1;
        } else {
            g_click_count = 1;
        }
        g_last_click_ms = t;
        g_last_click_x = px;
        g_last_click_y = py;
        g_last_click_btn = button;
    }
    int64_t click_state = g_click_count;

    if (button == 0) g_left_down = pressed;
    else if (button == 1) g_right_down = pressed;
    else if (button == 2) g_middle_down = pressed;
    pthread_mutex_unlock(&g_input_lock);

    CGEventType ev_type;
    CGMouseButton cg_btn;
    if (button == 0) {
        cg_btn = kCGMouseButtonLeft;
        ev_type = pressed ? kCGEventLeftMouseDown : kCGEventLeftMouseUp;
    } else if (button == 1) {
        cg_btn = kCGMouseButtonRight;
        ev_type = pressed ? kCGEventRightMouseDown : kCGEventRightMouseUp;
    } else {
        cg_btn = kCGMouseButtonCenter;
        ev_type = pressed ? kCGEventOtherMouseDown : kCGEventOtherMouseUp;
    }

    CGEventRef ev = CGEventCreateMouseEvent(NULL, ev_type, CGPointMake(px, py), cg_btn);
    if (ev) {
        CGEventSetIntegerValueField(ev, kCGMouseEventClickState, click_state);
        CGEventPost(kCGHIDEventTap, ev);
        CFRelease(ev);
    }
}

void ad_mac_mouse_wheel(int32_t delta_y) {
    if (delta_y == 0) {
        return;
    }
    int32_t pixels = delta_y / 3;
    if (pixels == 0) {
        pixels = delta_y > 0 ? 1 : -1;
    }
    CGEventRef ev = CGEventCreateScrollWheelEvent(NULL, kCGScrollEventUnitPixel, 1, pixels);
    if (ev) {
        CGEventPost(kCGHIDEventTap, ev);
        CFRelease(ev);
    }
}

static bool ad_mac_is_modifier_keycode(uint16_t keycode) {
    switch (keycode) {
        case 0x36: case 0x37: // Command derecho / izquierdo
        case 0x38: case 0x3C: // Shift
        case 0x3A: case 0x3D: // Option
        case 0x3B: case 0x3E: // Control
        case 0x39:            // Bloq Mayús
        case 0x3F:            // fn
            return true;
        default:
            return false;
    }
}

void ad_mac_key_event(uint16_t keycode, bool pressed, uint64_t flags) {
    CGEventRef ev = CGEventCreateKeyboardEvent(NULL, (CGKeyCode)keycode, pressed);
    if (ev) {
        // Un teclado real informa Cmd/Shift/Option/Control como "cambio de modificadores",
        // no como tecla apretada. Con KeyDown el Dock y la ventana de apps (Cmd+Tab),
        // Spotlight y varios atajos del sistema no veían el Cmd sostenido.
        if (ad_mac_is_modifier_keycode(keycode)) {
            CGEventSetType(ev, kCGEventFlagsChanged);
        }
        CGEventSetFlags(ev, (CGEventFlags)flags);
        CGEventPost(kCGHIDEventTap, ev);
        CFRelease(ev);
    }
}

void ad_mac_unicode_char(const uint16_t *utf16, size_t len) {
    if (!utf16 || len == 0) {
        return;
    }
    CGEventRef down = CGEventCreateKeyboardEvent(NULL, 0, true);
    if (down) {
        // Texto sin modificadores: si quedó Cmd/Control sostenido no tiene que convertirse
        // en un atajo (Cmd+A, Control+C...).
        CGEventSetFlags(down, (CGEventFlags)0);
        CGEventKeyboardSetUnicodeString(down, (UniCharCount)len, (const UniChar *)utf16);
        CGEventPost(kCGHIDEventTap, down);
        CFRelease(down);
    }
    CGEventRef up = CGEventCreateKeyboardEvent(NULL, 0, false);
    if (up) {
        CGEventSetFlags(up, (CGEventFlags)0);
        CGEventKeyboardSetUnicodeString(up, (UniCharCount)len, (const UniChar *)utf16);
        CGEventPost(kCGHIDEventTap, up);
        CFRelease(up);
    }
}

// Teclas multimedia (volumen, silencio, reproducir, siguiente, brillo): no son teclas
// comunes sino eventos "system defined" con el código NX_KEYTYPE_*.
void ad_mac_media_key(int32_t nx_key, bool pressed) {
    @autoreleasepool {
        NSInteger data1 = ((NSInteger)nx_key << 16) | ((pressed ? 0xA : 0xB) << 8);
        NSEvent *ev = [NSEvent otherEventWithType:NSEventTypeSystemDefined
                                         location:NSZeroPoint
                                    modifierFlags:(pressed ? 0xA00 : 0xB00)
                                        timestamp:0
                                     windowNumber:0
                                          context:nil
                                          subtype:8
                                            data1:data1
                                            data2:-1];
        CGEventRef cg = [ev CGEvent];
        if (cg) {
            CGEventPost(kCGHIDEventTap, cg);
        }
    }
}

bool ad_mac_cursor_pos(double *out_x, double *out_y) {
    if (!out_x || !out_y) {
        return false;
    }
    CGEventRef ev = CGEventCreate(NULL);
    if (!ev) {
        return false;
    }
    CGPoint pt = CGEventGetLocation(ev);
    CFRelease(ev);
    *out_x = pt.x;
    *out_y = pt.y;
    return true;
}

// ---------------------------------------------------------------------------
// Clipboard (NSPasteboard)
// ---------------------------------------------------------------------------

uint32_t ad_mac_clipboard_change_count(void) {
    @autoreleasepool {
        return (uint32_t)[[NSPasteboard generalPasteboard] changeCount];
    }
}

char *ad_mac_clipboard_read_text(void) {
    @autoreleasepool {
        NSString *s = [[NSPasteboard generalPasteboard] stringForType:NSPasteboardTypeString];
        if (!s) {
            return NULL;
        }
        if (s.length > 65536) {
            s = [s substringToIndex:65536];
        }
        const char *utf8 = [s UTF8String];
        return utf8 ? strdup(utf8) : NULL;
    }
}

bool ad_mac_clipboard_write_text(const char *utf8) {
    @autoreleasepool {
        if (!utf8) {
            return false;
        }
        NSString *s = [NSString stringWithUTF8String:utf8];
        if (!s) {
            return false;
        }
        NSPasteboard *pb = [NSPasteboard generalPasteboard];
        [pb clearContents];
        return [pb setString:s forType:NSPasteboardTypeString] ? true : false;
    }
}

char *ad_mac_clipboard_read_files(void) {
    @autoreleasepool {
        NSPasteboard *pb = [NSPasteboard generalPasteboard];
        NSDictionary *opts = @{ NSPasteboardURLReadingFileURLsOnlyKey : @YES };
        NSArray *urls = [pb readObjectsForClasses:@[ [NSURL class] ] options:opts];
        if (!urls || urls.count == 0) {
            return NULL;
        }
        NSMutableArray<NSString *> *paths = [NSMutableArray array];
        NSFileManager *fm = [NSFileManager defaultManager];
        uint64_t total_bytes = 0;
        for (NSURL *u in urls) {
            if (paths.count >= 32) {
                break;
            }
            if (![u isFileURL] || !u.path) {
                continue;
            }
            BOOL is_dir = NO;
            if (![fm fileExistsAtPath:u.path isDirectory:&is_dir] || is_dir) {
                continue;
            }
            NSDictionary *attrs = [fm attributesOfItemAtPath:u.path error:nil];
            uint64_t sz = [attrs[NSFileSize] unsignedLongLongValue];
            if (total_bytes + sz > 64ULL * 1024ULL * 1024ULL) {
                continue;
            }
            total_bytes += sz;
            [paths addObject:u.path];
        }
        if (paths.count == 0) {
            return NULL;
        }
        NSString *joined = [paths componentsJoinedByString:@"\n"];
        const char *utf8 = [joined UTF8String];
        return utf8 ? strdup(utf8) : NULL;
    }
}

bool ad_mac_clipboard_write_files(const char *const *paths, size_t count) {
    @autoreleasepool {
        if (!paths || count == 0) {
            return false;
        }
        NSMutableArray<NSURL *> *urls = [NSMutableArray arrayWithCapacity:count];
        for (size_t i = 0; i < count; i++) {
            if (!paths[i]) continue;
            NSString *p = [NSString stringWithUTF8String:paths[i]];
            if (p && p.length > 0) {
                [urls addObject:[NSURL fileURLWithPath:p]];
            }
        }
        if (urls.count == 0) {
            return false;
        }
        NSPasteboard *pb = [NSPasteboard generalPasteboard];
        [pb clearContents];
        return [pb writeObjects:urls] ? true : false;
    }
}

void ad_mac_free_str(char *p) {
    free(p);
}

// ---------------------------------------------------------------------------
// TCC permissions, user idle time, process RSS
// ---------------------------------------------------------------------------

bool ad_mac_has_screen_recording(void) {
    return CGPreflightScreenCaptureAccess() ? true : false;
}

bool ad_mac_request_screen_recording(void) {
    return CGRequestScreenCaptureAccess() ? true : false;
}

bool ad_mac_has_accessibility(void) {
    return AXIsProcessTrusted() ? true : false;
}

bool ad_mac_request_accessibility(void) {
    @autoreleasepool {
        NSDictionary *opts = @{ (__bridge id)kAXTrustedCheckOptionPrompt : @YES };
        return AXIsProcessTrustedWithOptions((__bridge CFDictionaryRef)opts) ? true : false;
    }
}

double ad_mac_user_idle_secs(void) {
    return CGEventSourceSecondsSinceLastEventType(
        kCGEventSourceStateCombinedSessionState,
        kCGAnyInputEventType
    );
}

double ad_mac_process_rss_mb(void) {
    mach_task_basic_info_data_t info;
    mach_msg_type_number_t count = MACH_TASK_BASIC_INFO_COUNT;
    if (task_info(mach_task_self(), MACH_TASK_BASIC_INFO, (task_info_t)&info, &count) == KERN_SUCCESS) {
        return (double)info.resident_size / (1024.0 * 1024.0);
    }
    return 0.0;
}

// ---------------------------------------------------------------------------
// Window placement (floating session panel)
// ---------------------------------------------------------------------------

// Moves/resizes the NSWindow that hosts `ns_view`. x/y are global top-left coordinates in
// points (like CGDisplayBounds); Cocoa frames are bottom-left based on the primary screen.
void ad_mac_set_view_window_frame(void *ns_view, double x, double y, double w, double h) {
    if (!ns_view) {
        return;
    }
    NSView *view = (__bridge NSView *)ns_view;
    dispatch_async(dispatch_get_main_queue(), ^{
        NSWindow *win = [view window];
        NSScreen *primary = [[NSScreen screens] firstObject];
        if (!win || !primary) {
            return;
        }
        double cocoa_y = primary.frame.size.height - (y + h);
        [win setFrame:NSMakeRect(x, cocoa_y, w, h) display:YES animate:NO];
    });
}
