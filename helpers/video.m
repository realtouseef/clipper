// The app's own reader for its recordings: hardware-decoded frames and the mic track, with no
// ffmpeg process and no copy through pipes. Linked into Clipper (see build.rs), used only by
// src/video.rs.
//
// Frames come out of the decoder as they are in the file and are converted on request: to what
// GPUI draws directly (NV12, full range, BT.601), or to BGRA, scaled on the way.

#import <AVFoundation/AVFoundation.h>
#import <VideoToolbox/VideoToolbox.h>

#pragma clang diagnostic ignored "-Wdeprecated-declarations"

typedef struct {
    int32_t width, height, audio;
    /// Of the video track.
    double start, duration;
    /// Of the whole file.
    double length;
} ClipperMovie;

static AVURLAsset *open_asset(const char *path) {
    NSURL *url = [NSURL fileURLWithFileSystemRepresentation:path isDirectory:NO relativeToURL:nil];
    return url ? [AVURLAsset URLAssetWithURL:url options:@{AVURLAssetPreferPreciseDurationAndTimingKey : @YES}] : nil;
}

/// File time a track's content starts at: its edit list can open with an empty stretch.
static double track_start(AVAssetTrack *t) {
    for (AVAssetTrackSegment *s in t.segments) {
        if (!s.empty) return CMTimeGetSeconds(s.timeMapping.target.start);
    }
    return CMTimeGetSeconds(t.timeRange.start);
}

/// Size, start of the first video frame, length of the video track and of the file.
int clipper_movie_probe(const char *path, ClipperMovie *out) {
    @autoreleasepool {
        AVURLAsset *asset = open_asset(path);
        AVAssetTrack *v = [asset tracksWithMediaType:AVMediaTypeVideo].firstObject;
        if (!v || v.formatDescriptions.count == 0) return 0;
        CMVideoDimensions d = CMVideoFormatDescriptionGetDimensions((__bridge CMVideoFormatDescriptionRef)v.formatDescriptions.firstObject);
        out->width = d.width;
        out->height = d.height;
        out->audio = [asset tracksWithMediaType:AVMediaTypeAudio].count > 0;
        out->start = track_start(v);
        out->duration = CMTimeGetSeconds(CMTimeRangeGetEnd(v.timeRange)) - out->start;
        // From the first content to the last, as ffprobe says it. (The asset's own duration can be
        // a few hundredths short when the sound is the longest.)
        double first = INFINITY, last = -INFINITY;
        for (AVAssetTrack *t in asset.tracks) {
            if (![t.mediaType isEqual:AVMediaTypeVideo] && ![t.mediaType isEqual:AVMediaTypeAudio]) continue;
            first = fmin(first, track_start(t));
            last = fmax(last, CMTimeGetSeconds(CMTimeRangeGetEnd(t.timeRange)));
        }
        out->length = last - first;
        return out->width > 0 && out->height > 0 && isfinite(out->duration);
    }
}

// ---------- video ----------

typedef struct {
    CVPixelBufferPoolRef pool;
    int width, height;
    OSType format;
} Pool;

typedef struct {
    void *asset, *track, *reader, *output;
    VTPixelTransferSessionRef transfer;
    Pool pools[2];
    int untagged, bt601;
} Video;

void *clipper_video_open(const char *path) {
    @autoreleasepool {
        AVURLAsset *asset = open_asset(path);
        AVAssetTrack *track = [asset tracksWithMediaType:AVMediaTypeVideo].firstObject;
        if (!track || track.formatDescriptions.count == 0) return NULL;
        Video *v = calloc(1, sizeof *v);
        v->asset = (__bridge_retained void *)asset;
        v->track = (__bridge_retained void *)track;
        // ffmpeg reads a file that doesn't name its color matrix as BT.601, so the exports do.
        CFTypeRef matrix = CMFormatDescriptionGetExtension((__bridge CMFormatDescriptionRef)track.formatDescriptions.firstObject, kCMFormatDescriptionExtension_YCbCrMatrix);
        v->untagged = matrix == NULL;
        v->bt601 = matrix && CFEqual(matrix, kCVImageBufferYCbCrMatrix_ITU_R_601_4);
        VTPixelTransferSessionCreate(NULL, &v->transfer);
        VTSessionSetProperty(v->transfer, kVTPixelTransferPropertyKey_DestinationYCbCrMatrix, kCVImageBufferYCbCrMatrix_ITU_R_601_4);
        return v;
    }
}

int clipper_video_bt601(void *p) {
    return ((Video *)p)->bt601;
}

static void stop_reading(Video *v) {
    if (v->reader) {
        AVAssetReader *r = (__bridge_transfer AVAssetReader *)v->reader;
        [r cancelReading];
        v->reader = NULL;
    }
    if (v->output) {
        (void)(__bridge_transfer id)v->output;
        v->output = NULL;
    }
}

/// The next frames come from file time `t` on.
int clipper_video_seek(void *p, double t) {
    Video *v = p;
    @autoreleasepool {
        stop_reading(v);
        AVAssetReader *reader = [AVAssetReader assetReaderWithAsset:(__bridge AVAsset *)v->asset error:nil];
        NSDictionary *settings = @{
            (id)kCVPixelBufferPixelFormatTypeKey : @[ @(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange), @(kCVPixelFormatType_420YpCbCr8BiPlanarFullRange) ],
            (id)kCVPixelBufferIOSurfacePropertiesKey : @{},
        };
        AVAssetReaderTrackOutput *out = [AVAssetReaderTrackOutput assetReaderTrackOutputWithTrack:(__bridge AVAssetTrack *)v->track outputSettings:settings];
        out.alwaysCopiesSampleData = NO;
        if (!reader || ![reader canAddOutput:out]) return 0;
        [reader addOutput:out];
        reader.timeRange = CMTimeRangeMake(CMTimeMakeWithSeconds(t > 0 ? t : 0, 90000), kCMTimePositiveInfinity);
        if (![reader startReading]) return 0;
        v->reader = (__bridge_retained void *)reader;
        v->output = (__bridge_retained void *)out;
        return 1;
    }
}

/// The next frame as decoded (release it), and its file time. NULL at the end.
CVPixelBufferRef clipper_video_next(void *p, double *pts) {
    Video *v = p;
    if (!v->output) return NULL;
    @autoreleasepool {
        for (;;) {
            CMSampleBufferRef s = [(__bridge AVAssetReaderTrackOutput *)v->output copyNextSampleBuffer];
            if (!s) return NULL;
            CVPixelBufferRef image = CMSampleBufferGetImageBuffer(s);
            if (image) {
                CVPixelBufferRetain(image);
                *pts = CMTimeGetSeconds(CMSampleBufferGetPresentationTimeStamp(s));
            }
            CFRelease(s);
            if (image) return image;
        }
    }
}

static CVPixelBufferPoolRef pool_for(Video *v, int w, int h, OSType format) {
    for (int i = 0; i < 2; i++) {
        Pool *p = &v->pools[i];
        if (p->pool && p->width == w && p->height == h && p->format == format) return p->pool;
    }
    Pool *p = v->pools[0].pool ? &v->pools[1] : &v->pools[0];
    if (p->pool) CVPixelBufferPoolRelease(p->pool);
    NSDictionary *attrs = @{
        (id)kCVPixelBufferPixelFormatTypeKey : @(format),
        (id)kCVPixelBufferWidthKey : @(w),
        (id)kCVPixelBufferHeightKey : @(h),
        (id)kCVPixelBufferIOSurfacePropertiesKey : @{},
        (id)kCVPixelBufferMetalCompatibilityKey : @YES,
    };
    *p = (Pool){.width = w, .height = h, .format = format};
    CVPixelBufferPoolCreate(NULL, NULL, (__bridge CFDictionaryRef)attrs, &p->pool);
    return p->pool;
}

/// `src` scaled to `w`×`h`: BGRA, or the NV12 that GPUI draws. Release it. NULL on failure.
CVPixelBufferRef clipper_video_convert(void *p, CVPixelBufferRef src, int w, int h, int bgra) {
    Video *v = p;
    @autoreleasepool {
        CVPixelBufferPoolRef pool = pool_for(v, w, h, bgra ? kCVPixelFormatType_32BGRA : kCVPixelFormatType_420YpCbCr8BiPlanarFullRange);
        CVPixelBufferRef out = NULL;
        if (!pool || CVPixelBufferPoolCreatePixelBuffer(NULL, pool, &out) != kCVReturnSuccess) return NULL;
        if (v->untagged) CVBufferSetAttachment(src, kCVImageBufferYCbCrMatrixKey, kCVImageBufferYCbCrMatrix_ITU_R_601_4, kCVAttachmentMode_ShouldPropagate);
        if (VTPixelTransferSessionTransferImage(v->transfer, src, out) != noErr) {
            CVPixelBufferRelease(out);
            return NULL;
        }
        return out;
    }
}

/// Lets go of the decoder and of buffers waiting to be used again, until the next seek.
void clipper_video_rest(void *p) {
    Video *v = p;
    @autoreleasepool {
        stop_reading(v);
        for (int i = 0; i < 2; i++)
            if (v->pools[i].pool) CVPixelBufferPoolFlush(v->pools[i].pool, kCVPixelBufferPoolFlushExcessBuffers);
    }
}

void clipper_video_close(void *p) {
    Video *v = p;
    @autoreleasepool {
        stop_reading(v);
        for (int i = 0; i < 2; i++)
            if (v->pools[i].pool) CVPixelBufferPoolRelease(v->pools[i].pool);
        if (v->transfer) {
            VTPixelTransferSessionInvalidate(v->transfer);
            CFRelease(v->transfer);
        }
        (void)(__bridge_transfer id)v->track;
        (void)(__bridge_transfer id)v->asset;
        free(v);
    }
}

// ---------- sound ----------

typedef struct {
    void *asset, *track, *reader, *output;
    CMSampleBufferRef held;
    int rate;
} Sound;

/// The first audio track, read as mono 32-bit float at `rate`. NULL without one.
void *clipper_sound_open(const char *path, int rate) {
    @autoreleasepool {
        AVURLAsset *asset = open_asset(path);
        AVAssetTrack *track = [asset tracksWithMediaType:AVMediaTypeAudio].firstObject;
        if (!track) return NULL;
        Sound *s = calloc(1, sizeof *s);
        s->asset = (__bridge_retained void *)asset;
        s->track = (__bridge_retained void *)track;
        s->rate = rate;
        return s;
    }
}

static void stop_sound(Sound *s) {
    if (s->held) CFRelease(s->held);
    s->held = NULL;
    if (s->reader) {
        AVAssetReader *r = (__bridge_transfer AVAssetReader *)s->reader;
        [r cancelReading];
        s->reader = NULL;
    }
    if (s->output) {
        (void)(__bridge_transfer id)s->output;
        s->output = NULL;
    }
}

int clipper_sound_seek(void *p, double t) {
    Sound *s = p;
    @autoreleasepool {
        stop_sound(s);
        AVAssetReader *reader = [AVAssetReader assetReaderWithAsset:(__bridge AVAsset *)s->asset error:nil];
        NSDictionary *settings = @{
            AVFormatIDKey : @(kAudioFormatLinearPCM),
            AVSampleRateKey : @(s->rate),
            AVNumberOfChannelsKey : @1,
            AVLinearPCMBitDepthKey : @32,
            AVLinearPCMIsFloatKey : @YES,
            AVLinearPCMIsNonInterleaved : @NO,
            AVLinearPCMIsBigEndianKey : @NO,
        };
        AVAssetReaderTrackOutput *out = [AVAssetReaderTrackOutput assetReaderTrackOutputWithTrack:(__bridge AVAssetTrack *)s->track outputSettings:settings];
        out.alwaysCopiesSampleData = NO;
        if (!reader || ![reader canAddOutput:out]) return 0;
        [reader addOutput:out];
        reader.timeRange = CMTimeRangeMake(CMTimeMakeWithSeconds(t > 0 ? t : 0, s->rate), kCMTimePositiveInfinity);
        if (![reader startReading]) return 0;
        s->reader = (__bridge_retained void *)reader;
        s->output = (__bridge_retained void *)out;
        return 1;
    }
}

/// Reads the next run of samples; returns how many and the file time of the first. 0 at the end.
int clipper_sound_next(void *p, double *pts) {
    Sound *s = p;
    if (s->held) CFRelease(s->held);
    s->held = NULL;
    if (!s->output) return 0;
    @autoreleasepool {
        for (;;) {
            CMSampleBufferRef b = [(__bridge AVAssetReaderTrackOutput *)s->output copyNextSampleBuffer];
            if (!b) return 0;
            int n = (int)CMSampleBufferGetNumSamples(b);
            CMBlockBufferRef data = CMSampleBufferGetDataBuffer(b);
            if (n > 0 && data && CMBlockBufferGetDataLength(data) >= (size_t)n * sizeof(float)) {
                *pts = CMTimeGetSeconds(CMSampleBufferGetPresentationTimeStamp(b));
                s->held = b;
                return n;
            }
            CFRelease(b);
        }
    }
}

/// Copies the run `clipper_sound_next` just read.
void clipper_sound_copy(void *p, float *out, int n) {
    Sound *s = p;
    if (s->held) CMBlockBufferCopyDataBytes(CMSampleBufferGetDataBuffer(s->held), 0, (size_t)n * sizeof(float), out);
}

void clipper_sound_close(void *p) {
    Sound *s = p;
    @autoreleasepool {
        stop_sound(s);
        (void)(__bridge_transfer id)s->track;
        (void)(__bridge_transfer id)s->asset;
        free(s);
    }
}
