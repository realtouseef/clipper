// Exports, without ffmpeg: every frame is drawn by the graphics chip (helpers/export.metal) and
// goes straight on to the video encoder next to it. Linked into Clipper (see build.rs), used only
// by src/gpu.rs, which says what's in each frame.
//
// A frame: the recording's picture as RGB, with what belongs on the screen (blur boxes, the
// cursor, click rings) → scaled into its place on the canvas, with the layers around it → NV12 →
// encoder → file. Up to `AHEAD` frames are on the graphics chip at a time.

#import <AVFoundation/AVFoundation.h>
#import <Metal/Metal.h>
#import <MetalPerformanceShaders/MetalPerformanceShaders.h>
#import <VideoToolbox/VideoToolbox.h>
#import <simd/simd.h>
#import <stdatomic.h>

#pragma clang diagnostic ignored "-Wdeprecated-declarations"

enum { AHEAD = 3, WAITING = 12 };

/// The same as in src/gpu.rs.
typedef struct {
    int32_t width, height, fps, sound_rate;
    float quality;
} ClipperOutput;

enum { PICTURE, FILL, BLUR, PIXELATE, SCREEN, CAMERA };

typedef struct {
    int32_t kind, image;
    float x, y, w, h;
    float radius, amount;
    float cells[2], color[3];
} ClipperLayer;

typedef struct {
    CVPixelBufferRef buffer;
    /// The part that shows.
    int32_t crop[4];
    int32_t bt601, mirror;
} ClipperVideo;

typedef struct {
    ClipperVideo screen, camera;
    const ClipperLayer *on_screen, *on_canvas;
    int32_t on_screen_count, on_canvas_count;
    /// Draw the whole screen, not only the part that shows (a box reaches outside it).
    int32_t whole;
} ClipperFrame;

/// The same as in helpers/export.metal.
typedef struct { simd_float4 at; simd_float2 target; } Place;
typedef struct { simd_float4 luma, chroma; } Video;
typedef struct { simd_float4 at, color; simd_float2 cells; float radius; } Layer;
typedef struct { simd_float4 from, at; float radius; } Scale;

static const MTLPixelFormat PICTURES = MTLPixelFormatRGB10A2Unorm, EXACT = MTLPixelFormatRGBA16Float;

/// A frame the graphics chip is drawing, and what it reads until it's done.
@interface ClipperShot : NSObject
@property(strong) id<MTLCommandBuffer> work;
@property(strong) NSMutableArray *held;
@property(assign) CVPixelBufferRef result;
@property(assign) int64_t index;
@end
@implementation ClipperShot
- (void)dealloc {
    if (_result) CVPixelBufferRelease(_result);
}
@end

@interface ClipperExporter : NSObject {
@public
    ClipperOutput out;
    NSURL *url;
    id<MTLDevice> device;
    id<MTLCommandQueue> queue;
    id<MTLRenderPipelineState> video, picture, fill, part, average, blocks, across, down, luma, chroma;
    CVMetalTextureCacheRef cache;
    /// What's drawn into on the way, used again for every frame.
    NSMutableDictionary<NSString *, id<MTLTexture>> *work;
    NSMutableDictionary<NSNumber *, id<MTLTexture>> *images;
    int last_image;
    NSMutableArray<ClipperShot *> *shots;
    int64_t frames;

    VTCompressionSessionRef encoder;
    dispatch_semaphore_t room;
    AVAssetWriter *writer;
    AVAssetWriterInput *pictures, *sound;
    CMAudioFormatDescriptionRef sound_format;
    atomic_bool started, stopped;
    NSString *problem;
}
@end

@implementation ClipperExporter
- (void)dealloc {
    if (encoder) {
        VTCompressionSessionInvalidate(encoder);
        CFRelease(encoder);
    }
    if (cache) CFRelease(cache);
    if (sound_format) CFRelease(sound_format);
}
@end

/// Remembers the first thing that went wrong; everything waiting gives up.
static int fail(ClipperExporter *e, NSString *what, NSError *error) {
    @synchronized(e) {
        if (!e->problem) e->problem = error ? [NSString stringWithFormat:@"%@: %@", what, error.localizedDescription] : what;
    }
    atomic_store(&e->stopped, true);
    return 0;
}

// ---------- setting up ----------

static id<MTLRenderPipelineState> pipeline(ClipperExporter *e, id<MTLLibrary> library, NSString *name, MTLPixelFormat format, BOOL blends) {
    MTLRenderPipelineDescriptor *d = [MTLRenderPipelineDescriptor new];
    d.vertexFunction = [library newFunctionWithName:@"place"];
    d.fragmentFunction = [library newFunctionWithName:name];
    MTLRenderPipelineColorAttachmentDescriptor *c = d.colorAttachments[0];
    c.pixelFormat = format;
    c.blendingEnabled = blends;
    c.sourceRGBBlendFactor = MTLBlendFactorSourceAlpha;
    c.destinationRGBBlendFactor = MTLBlendFactorOneMinusSourceAlpha;
    c.sourceAlphaBlendFactor = MTLBlendFactorOne;
    c.destinationAlphaBlendFactor = MTLBlendFactorOneMinusSourceAlpha;
    NSError *error = nil;
    id<MTLRenderPipelineState> p = [e->device newRenderPipelineStateWithDescriptor:d error:&error];
    if (!p) fail(e, @"Could not prepare the graphics chip", error);
    return p;
}

static int open_encoder(ClipperExporter *e) {
    NSDictionary *spec = @{(id)kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder : @YES};
    NSDictionary *source = @{
        (id)kCVPixelBufferPixelFormatTypeKey : @(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange),
        (id)kCVPixelBufferWidthKey : @(e->out.width),
        (id)kCVPixelBufferHeightKey : @(e->out.height),
        (id)kCVPixelBufferIOSurfacePropertiesKey : @{},
        (id)kCVPixelBufferMetalCompatibilityKey : @YES,
    };
    if (VTCompressionSessionCreate(NULL, e->out.width, e->out.height, kCMVideoCodecType_H264, (__bridge CFDictionaryRef)spec, (__bridge CFDictionaryRef)source, NULL, NULL, NULL, &e->encoder) != noErr)
        return fail(e, @"This Mac has no video encoder for this size", nil);
    NSDictionary *wanted = @{
        (id)kVTCompressionPropertyKey_ProfileLevel : (id)kVTProfileLevel_H264_High_AutoLevel,
        (id)kVTCompressionPropertyKey_Quality : @(e->out.quality),
        (id)kVTCompressionPropertyKey_RealTime : @NO,
        // Frames that look ahead make screen recordings larger, not smaller.
        (id)kVTCompressionPropertyKey_AllowFrameReordering : @NO,
        (id)kVTCompressionPropertyKey_ExpectedFrameRate : @(e->out.fps),
        // Keyframes as far apart as x264 puts them; closer together they'd be most of the file.
        (id)kVTCompressionPropertyKey_MaxKeyFrameInterval : @250,
        // The recording's own labels (what ScreenCaptureKit gives), so colors look as in the editor.
        (id)kVTCompressionPropertyKey_ColorPrimaries : (id)kCVImageBufferColorPrimaries_ITU_R_709_2,
        (id)kVTCompressionPropertyKey_TransferFunction : (id)kCVImageBufferTransferFunction_sRGB,
        (id)kVTCompressionPropertyKey_YCbCrMatrix : (id)kCVImageBufferYCbCrMatrix_ITU_R_709_2,
    };
    for (NSString *key in wanted) {
        OSStatus s = VTSessionSetProperty(e->encoder, (__bridge CFStringRef)key, (__bridge CFTypeRef)wanted[key]);
        // Constant quality is the one it can't do without (Macs with an Intel chip don't have it).
        if (s != noErr && [key isEqual:(id)kVTCompressionPropertyKey_Quality]) return fail(e, @"This Mac's video encoder can't keep a quality", nil);
    }
    if (VTCompressionSessionPrepareToEncodeFrames(e->encoder) != noErr || !VTCompressionSessionGetPixelBufferPool(e->encoder)) return fail(e, @"The video encoder didn't start", nil);
    return 1;
}

static int open_exporter(ClipperExporter *e, const char *shaders, const char *path) {
    e->url = [NSURL fileURLWithFileSystemRepresentation:path isDirectory:NO relativeToURL:nil];
    e->device = MTLCreateSystemDefaultDevice();
    e->queue = [e->device newCommandQueue];
    if (!e->queue || CVMetalTextureCacheCreate(NULL, NULL, e->device, NULL, &e->cache) != kCVReturnSuccess) return fail(e, @"No graphics chip to draw with", nil);
    NSError *error = nil;
    id<MTLLibrary> library = [e->device newLibraryWithSource:@(shaders) options:nil error:&error];
    if (!library) return fail(e, @"Could not prepare the graphics chip", error);
    e->video = pipeline(e, library, @"video", PICTURES, NO);
    e->picture = pipeline(e, library, @"picture", PICTURES, YES);
    e->fill = pipeline(e, library, @"fill", PICTURES, YES);
    e->part = pipeline(e, library, @"part", EXACT, NO);
    e->average = pipeline(e, library, @"average", EXACT, NO);
    e->blocks = pipeline(e, library, @"blocks", PICTURES, NO);
    e->across = pipeline(e, library, @"across", EXACT, NO);
    e->down = pipeline(e, library, @"down", PICTURES, YES);
    e->luma = pipeline(e, library, @"luma", MTLPixelFormatR8Unorm, NO);
    e->chroma = pipeline(e, library, @"chroma", MTLPixelFormatRG8Unorm, NO);
    if (e->problem) return 0;
    e->work = [NSMutableDictionary new];
    e->images = [NSMutableDictionary new];
    e->shots = [NSMutableArray new];
    e->room = dispatch_semaphore_create(WAITING);

    [NSFileManager.defaultManager removeItemAtURL:e->url error:nil];
    e->writer = [AVAssetWriter assetWriterWithURL:e->url fileType:AVFileTypeMPEG4 error:&error];
    if (!e->writer) return fail(e, @"Could not write the video", error);
    // Plays while it downloads.
    e->writer.shouldOptimizeForNetworkUse = YES;
    if (e->out.sound_rate) {
        // About 140 kbit/s for a voice, and little while nobody speaks. (Without the quality a voice
        // gets 60, and sounds like it.)
        NSDictionary *settings = @{
            AVFormatIDKey : @(kAudioFormatMPEG4AAC), AVSampleRateKey : @(e->out.sound_rate), AVNumberOfChannelsKey : @1,
            AVEncoderBitRateStrategyKey : AVAudioBitRateStrategy_Variable, AVEncoderAudioQualityForVBRKey : @(AVAudioQualityMax),
        };
        if (![e->writer canApplyOutputSettings:settings forMediaType:AVMediaTypeAudio]) return fail(e, @"Could not write the sound", nil);
        e->sound = [AVAssetWriterInput assetWriterInputWithMediaType:AVMediaTypeAudio outputSettings:settings];
        AudioStreamBasicDescription d = {
            .mSampleRate = e->out.sound_rate, .mFormatID = kAudioFormatLinearPCM, .mFormatFlags = kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
            .mBytesPerPacket = 4, .mFramesPerPacket = 1, .mBytesPerFrame = 4, .mChannelsPerFrame = 1, .mBitsPerChannel = 32,
        };
        CMAudioFormatDescriptionCreate(NULL, &d, 0, NULL, 0, NULL, NULL, &e->sound_format);
    }
    return open_encoder(e);
}

/// Starts an MP4 at `path`. Always returns one: ask `clipper_export_problem` whether it works.
void *clipper_export_open(const char *shaders, const char *path, const ClipperOutput *out) {
    @autoreleasepool {
        ClipperExporter *e = [ClipperExporter new];
        e->out = *out;
        open_exporter(e, shaders, path);
        return (__bridge_retained void *)e;
    }
}

/// What went wrong, if anything; copied into `text`.
int clipper_export_problem(void *p, char *text, int size) {
    ClipperExporter *e = (__bridge ClipperExporter *)p;
    @synchronized(e) {
        if (!e->problem) return 0;
        strlcpy(text, e->problem.UTF8String, size);
        return 1;
    }
}

// ---------- the file ----------

/// Waits until `input` takes more. The other track has to keep coming meanwhile, so sound and
/// pictures arrive on threads of their own.
static BOOL ready(ClipperExporter *e, AVAssetWriterInput *input) {
    while (!input.readyForMoreMediaData) {
        if (atomic_load(&e->stopped)) return NO;
        if (e->writer.status != AVAssetWriterStatusWriting) return fail(e, @"Could not write the video", e->writer.error);
        usleep(300);
    }
    return YES;
}

/// The encoder is done with a frame. (Called in the order they go into the file.)
static void encoded(ClipperExporter *e, OSStatus status, CMSampleBufferRef sample) {
    dispatch_semaphore_signal(e->room);
    if (atomic_load(&e->stopped)) return;
    if (status != noErr || !sample) {
        fail(e, [NSString stringWithFormat:@"The video encoder stopped (%d)", (int)status], nil);
        return;
    }
    @autoreleasepool {
        if (!e->pictures) {
            // Only now is it known what the encoder makes.
            e->pictures = [AVAssetWriterInput assetWriterInputWithMediaType:AVMediaTypeVideo outputSettings:nil sourceFormatHint:CMSampleBufferGetFormatDescription(sample)];
            e->pictures.mediaTimeScale = e->out.fps * 512;
            [e->writer addInput:e->pictures];
            if (e->sound) [e->writer addInput:e->sound];
            if (![e->writer startWriting]) {
                fail(e, @"Could not write the video", e->writer.error);
                return;
            }
            [e->writer startSessionAtSourceTime:kCMTimeZero];
            atomic_store(&e->started, true);
        }
        if (ready(e, e->pictures) && ![e->pictures appendSampleBuffer:sample]) fail(e, @"Could not write the video", e->writer.error);
    }
}

/// The next `n` samples of the sound, from sample `at` on. Waits until they're taken; called from
/// a thread of its own. `n` = 0 ends it.
int clipper_export_sound(void *p, const float *samples, int n, int64_t at) {
    ClipperExporter *e = (__bridge ClipperExporter *)p;
    while (!atomic_load(&e->started)) {
        if (atomic_load(&e->stopped)) return 0;
        usleep(300);
    }
    @autoreleasepool {
        if (n == 0) {
            [e->sound markAsFinished];
            return 1;
        }
        if (!ready(e, e->sound)) return 0;
        size_t size = (size_t)n * sizeof(float);
        CMBlockBufferRef data = NULL;
        CMSampleBufferRef sample = NULL;
        CMSampleTimingInfo time = {CMTimeMake(1, e->out.sound_rate), CMTimeMake(at, e->out.sound_rate), kCMTimeInvalid};
        size_t each = sizeof(float);
        BOOL ok = CMBlockBufferCreateWithMemoryBlock(NULL, NULL, size, NULL, NULL, 0, size, kCMBlockBufferAssureMemoryNowFlag, &data) == noErr &&
                  CMBlockBufferReplaceDataBytes(samples, data, 0, size) == noErr &&
                  CMSampleBufferCreateReady(NULL, data, e->sound_format, n, 1, &time, 1, &each, &sample) == noErr && [e->sound appendSampleBuffer:sample];
        if (sample) CFRelease(sample);
        if (data) CFRelease(data);
        return ok ? 1 : fail(e, @"Could not write the sound", e->writer.error);
    }
}

// ---------- drawing ----------

/// A picture for the layers, straight alpha, `w` × `h` × 4 bytes. Returns its number.
int clipper_export_image(void *p, int w, int h, const uint8_t *rgba) {
    ClipperExporter *e = (__bridge ClipperExporter *)p;
    @autoreleasepool {
        MTLTextureDescriptor *d = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatRGBA8Unorm width:w height:h mipmapped:NO];
        d.storageMode = MTLStorageModeShared;
        id<MTLTexture> t = [e->device newTextureWithDescriptor:d];
        if (!t) return fail(e, @"Out of graphics memory", nil);
        [t replaceRegion:MTLRegionMake2D(0, 0, w, h) mipmapLevel:0 withBytes:rgba bytesPerRow:(NSUInteger)w * 4];
        e->images[@(++e->last_image)] = t;
        return e->last_image;
    }
}

/// (Frames already being drawn keep what they use.)
void clipper_export_forget(void *p, int image) {
    ClipperExporter *e = (__bridge ClipperExporter *)p;
    [e->images removeObjectForKey:@(image)];
}

/// A texture to draw into, at least `w` × `h`.
static id<MTLTexture> workspace(ClipperExporter *e, NSString *name, NSUInteger w, NSUInteger h, MTLPixelFormat format) {
    id<MTLTexture> t = e->work[name];
    if (t.width >= w && t.height >= h) return t;
    MTLTextureDescriptor *d = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:format width:MAX(w, t.width) height:MAX(h, t.height) mipmapped:NO];
    d.storageMode = MTLStorageModePrivate;
    d.usage = MTLTextureUsageRenderTarget | MTLTextureUsageShaderRead;
    t = [e->device newTextureWithDescriptor:d];
    e->work[name] = t;
    return t;
}

static id<MTLRenderCommandEncoder> pass(ClipperShot *s, id<MTLTexture> target, BOOL keep) {
    MTLRenderPassDescriptor *d = [MTLRenderPassDescriptor renderPassDescriptor];
    d.colorAttachments[0].texture = target;
    d.colorAttachments[0].loadAction = keep ? MTLLoadActionLoad : MTLLoadActionDontCare;
    d.colorAttachments[0].storeAction = MTLStoreActionStore;
    return [s.work renderCommandEncoderWithDescriptor:d];
}

static void draw(id<MTLRenderCommandEncoder> c, id<MTLRenderPipelineState> how, simd_float4 at, id<MTLTexture> target, const void *what, size_t size) {
    Place place = {at, {target.width, target.height}};
    [c setRenderPipelineState:how];
    [c setVertexBytes:&place length:sizeof place atIndex:0];
    if (what) [c setFragmentBytes:what length:size atIndex:0];
    [c drawPrimitives:MTLPrimitiveTypeTriangleStrip vertexStart:0 vertexCount:4];
}

/// One plane of a video frame as the graphics chip sees it.
static id<MTLTexture> plane(ClipperExporter *e, ClipperShot *s, CVPixelBufferRef b, int i) {
    CVMetalTextureRef t = NULL;
    MTLPixelFormat format = i ? MTLPixelFormatRG8Unorm : MTLPixelFormatR8Unorm;
    NSDictionary *usage = @{(id)kCVMetalTextureUsage : @(MTLTextureUsageShaderRead | MTLTextureUsageRenderTarget)};
    CVMetalTextureCacheCreateTextureFromImage(NULL, e->cache, b, (__bridge CFDictionaryRef)usage, format, CVPixelBufferGetWidthOfPlane(b, i), CVPixelBufferGetHeightOfPlane(b, i), i, &t);
    if (!t) return nil;
    [s.held addObject:(__bridge_transfer id)t];
    return CVMetalTextureGetTexture(t);
}

static simd_float4 box(const int32_t v[4]) {
    return simd_make_float4(v[0], v[1], v[2], v[3]);
}

/// A video frame as RGB, with the layers that belong on it. Only what's inside `crop` is drawn,
/// unless `whole`.
static id<MTLTexture> decoded(ClipperExporter *e, ClipperShot *s, const ClipperVideo *v, NSString *name, BOOL whole, const ClipperLayer *layers, int count) {
    NSUInteger w = CVPixelBufferGetWidth(v->buffer), h = CVPixelBufferGetHeight(v->buffer);
    CVPixelBufferRetain(v->buffer);
    [s.held addObject:(__bridge_transfer id)v->buffer];
    id<MTLTexture> y = plane(e, s, v->buffer, 0), cbcr = plane(e, s, v->buffer, 1), into = workspace(e, name, w, h, PICTURES);
    if (!y || !cbcr || !into) return nil;
    BOOL full = CVPixelBufferGetPixelFormatType(v->buffer) == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange;
    double kr = v->bt601 ? 0.299 : 0.2126, kb = v->bt601 ? 0.114 : 0.0722, kg = 1 - kr - kb, c = full ? 1 : 255.0 / 224;
    Video how = {
        {full ? 0 : 16.0 / 255, full ? 1 : 255.0 / 219, w, v->mirror},
        {c * 2 * (1 - kr), -c * 2 * (1 - kb) * kb / kg, -c * 2 * (1 - kr) * kr / kg, c * 2 * (1 - kb)},
    };
    id<MTLRenderCommandEncoder> r = pass(s, into, NO);
    [r setFragmentTexture:y atIndex:0];
    [r setFragmentTexture:cbcr atIndex:1];
    draw(r, e->video, whole ? simd_make_float4(0, 0, w, h) : box(v->crop), into, &how, sizeof how);

    for (int i = 0; i < count; i++) {
        const ClipperLayer *l = &layers[i];
        simd_float4 at = {l->x, l->y, l->w, l->h};
        Layer what = {at, {l->color[0], l->color[1], l->color[2], 1}, {l->cells[0], l->cells[1]}, l->radius};
        if (l->kind == PICTURE) {
            [r setFragmentTexture:e->images[@(l->image)] atIndex:0];
            draw(r, e->picture, at, into, &what, sizeof what);
        } else if (l->kind == FILL) {
            draw(r, e->fill, at, into, &what, sizeof what);
        } else if (l->kind == PIXELATE) {
            [r endEncoding];
            id<MTLTexture> cells = workspace(e, @"cells", l->cells[0], l->cells[1], EXACT);
            id<MTLRenderCommandEncoder> a = pass(s, cells, NO);
            [a setFragmentTexture:into atIndex:0];
            draw(a, e->average, simd_make_float4(0, 0, l->cells[0], l->cells[1]), cells, &what, sizeof what);
            [a endEncoding];
            r = pass(s, into, YES);
            [r setFragmentTexture:cells atIndex:0];
            draw(r, e->blocks, at, into, &what, sizeof what);
        } else if (l->kind == BLUR) {
            [r endEncoding];
            // (Its own size exactly: the blur repeats the edge of what it's given.)
            MTLTextureDescriptor *d = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:EXACT width:l->w height:l->h mipmapped:NO];
            d.storageMode = MTLStorageModePrivate;
            d.usage = MTLTextureUsageRenderTarget | MTLTextureUsageShaderRead | MTLTextureUsageShaderWrite;
            NSString *from = [NSString stringWithFormat:@"blur %g %g", l->w, l->h], *to = [from stringByAppendingString:@" done"];
            for (NSString *n in @[ from, to ])
                if (!e->work[n]) e->work[n] = [e->device newTextureWithDescriptor:d];
            id<MTLRenderCommandEncoder> a = pass(s, e->work[from], NO);
            [a setFragmentTexture:into atIndex:0];
            draw(a, e->part, simd_make_float4(0, 0, l->w, l->h), e->work[from], &what, sizeof what);
            [a endEncoding];
            MPSImageGaussianBlur *blur = [[MPSImageGaussianBlur alloc] initWithDevice:e->device sigma:l->amount];
            blur.edgeMode = MPSImageEdgeModeClamp;
            [blur encodeToCommandBuffer:s.work sourceTexture:e->work[from] destinationTexture:e->work[to]];
            r = pass(s, into, YES);
            [r setFragmentTexture:e->work[to] atIndex:0];
            draw(r, e->picture, at, into, &what, sizeof what);
        }
    }
    [r endEncoding];
    return into;
}

/// The first half of scaling a video's part to `w` pixels wide.
static id<MTLTexture> narrowed(ClipperExporter *e, ClipperShot *s, id<MTLTexture> from, const ClipperVideo *v, const ClipperLayer *l, NSString *name) {
    id<MTLTexture> into = workspace(e, name, l->w, v->crop[3], EXACT);
    Scale how = {box(v->crop), {l->x, l->y, l->w, l->h}, l->radius};
    id<MTLRenderCommandEncoder> r = pass(s, into, NO);
    [r setFragmentTexture:from atIndex:0];
    draw(r, e->across, simd_make_float4(0, 0, l->w, v->crop[3]), into, &how, sizeof how);
    [r endEncoding];
    return into;
}

/// The oldest frame being drawn is done: on to the encoder.
static int hand_over(ClipperExporter *e) {
    ClipperShot *s = e->shots.firstObject;
    [e->shots removeObjectAtIndex:0];
    [s.work waitUntilCompleted];
    if (s.work.status != MTLCommandBufferStatusCompleted) return fail(e, @"The graphics chip stopped", s.work.error);
    [s.held removeAllObjects];
    // The encoder keeps a few frames back before it lets the first one go, so this can't wait for ever.
    dispatch_semaphore_wait(e->room, dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_SEC));
    OSStatus status = VTCompressionSessionEncodeFrameWithOutputHandler(e->encoder, s.result, CMTimeMake(s.index * 512, e->out.fps * 512), CMTimeMake(512, e->out.fps * 512), NULL, NULL, ^(OSStatus status, VTEncodeInfoFlags flags, CMSampleBufferRef sample) {
        encoded(e, status, sample);
    });
    return status == noErr ? 1 : fail(e, [NSString stringWithFormat:@"The video encoder stopped (%d)", (int)status], nil);
}

/// Draws the next frame. Returns while it's still being made, 0 when the export is over.
int clipper_export_frame(void *p, const ClipperFrame *f) {
    ClipperExporter *e = (__bridge ClipperExporter *)p;
    @autoreleasepool {
        if (atomic_load(&e->stopped)) return 0;
        if (e->shots.count >= AHEAD && !hand_over(e)) return 0;
        ClipperShot *s = [ClipperShot new];
        s.held = [NSMutableArray new];
        s.index = e->frames++;
        s.work = [e->queue commandBuffer];
        CVPixelBufferRef result = NULL;
        if (CVPixelBufferPoolCreatePixelBuffer(NULL, VTCompressionSessionGetPixelBufferPool(e->encoder), &result) != kCVReturnSuccess) return fail(e, @"Out of memory for the video", nil);
        s.result = result;

        id<MTLTexture> screen = decoded(e, s, &f->screen, @"screen", f->whole, f->on_screen, f->on_screen_count);
        id<MTLTexture> camera = f->camera.buffer ? decoded(e, s, &f->camera, @"camera", NO, NULL, 0) : nil;
        id<MTLTexture> canvas = workspace(e, @"canvas", e->out.width, e->out.height, PICTURES);
        if (!screen || !canvas || (f->camera.buffer && !camera)) return fail(e, @"Could not read the recording's picture", nil);
        for (int i = 0; i < f->on_canvas_count; i++) {
            const ClipperLayer *l = &f->on_canvas[i];
            if (l->kind == SCREEN) screen = narrowed(e, s, screen, &f->screen, l, @"screen across");
            if (l->kind == CAMERA) camera = narrowed(e, s, camera, &f->camera, l, @"camera across");
        }
        id<MTLRenderCommandEncoder> r = pass(s, canvas, NO);
        for (int i = 0; i < f->on_canvas_count; i++) {
            const ClipperLayer *l = &f->on_canvas[i];
            simd_float4 at = {l->x, l->y, l->w, l->h};
            if (l->kind == PICTURE) {
                Layer what = {.at = at};
                [r setFragmentTexture:e->images[@(l->image)] atIndex:0];
                draw(r, e->picture, at, canvas, &what, sizeof what);
            } else {
                const ClipperVideo *v = l->kind == SCREEN ? &f->screen : &f->camera;
                Scale how = {box(v->crop), at, l->radius};
                [r setFragmentTexture:l->kind == SCREEN ? screen : camera atIndex:0];
                draw(r, e->down, at, canvas, &how, sizeof how);
            }
        }
        [r endEncoding];

        id<MTLTexture> planes[2] = {plane(e, s, result, 0), plane(e, s, result, 1)};
        if (!planes[0] || !planes[1]) return fail(e, @"Could not hand the picture to the encoder", nil);
        for (int i = 0; i < 2; i++) {
            id<MTLRenderCommandEncoder> o = pass(s, planes[i], NO);
            [o setFragmentTexture:canvas atIndex:0];
            draw(o, i ? e->chroma : e->luma, simd_make_float4(0, 0, planes[i].width, planes[i].height), planes[i], NULL, 0);
            [o endEncoding];
        }
        CVBufferSetAttachment(result, kCVImageBufferColorPrimariesKey, kCVImageBufferColorPrimaries_ITU_R_709_2, kCVAttachmentMode_ShouldPropagate);
        CVBufferSetAttachment(result, kCVImageBufferTransferFunctionKey, kCVImageBufferTransferFunction_sRGB, kCVAttachmentMode_ShouldPropagate);
        CVBufferSetAttachment(result, kCVImageBufferYCbCrMatrixKey, kCVImageBufferYCbCrMatrix_ITU_R_709_2, kCVAttachmentMode_ShouldPropagate);
        [s.work commit];
        [e->shots addObject:s];
        if (s.index % 60 == 0) CVMetalTextureCacheFlush(e->cache, 0);
        return 1;
    }
}

// ---------- the end ----------

/// The last frame was drawn: all that are still being made go into the file. (The sound has to keep
/// coming until this is over.)
int clipper_export_drain(void *p) {
    ClipperExporter *e = (__bridge ClipperExporter *)p;
    @autoreleasepool {
        while (e->shots.count)
            if (!hand_over(e)) return 0;
        if (VTCompressionSessionCompleteFrames(e->encoder, kCMTimeInvalid) != noErr) return fail(e, @"The video encoder didn't finish", nil);
        if (atomic_load(&e->stopped)) return 0;
        if (!atomic_load(&e->started)) return fail(e, @"The recording has no pictures", nil);
        [e->pictures markAsFinished];
        return 1;
    }
}

/// Both tracks have ended: completes the file.
int clipper_export_finish(void *p) {
    ClipperExporter *e = (__bridge ClipperExporter *)p;
    @autoreleasepool {
        if (atomic_load(&e->stopped)) return 0;
        dispatch_semaphore_t done = dispatch_semaphore_create(0);
        [e->writer finishWritingWithCompletionHandler:^{
            dispatch_semaphore_signal(done);
        }];
        dispatch_semaphore_wait(done, DISPATCH_TIME_FOREVER);
        return e->writer.status == AVAssetWriterStatusCompleted ? 1 : fail(e, @"Could not finish the video", e->writer.error);
    }
}

/// Everything waiting gives up (the sound's thread, for one).
void clipper_export_stop(void *p) {
    ClipperExporter *e = (__bridge ClipperExporter *)p;
    atomic_store(&e->stopped, true);
}

/// Nothing may be using it any more. An unfinished file is deleted.
void clipper_export_close(void *p) {
    @autoreleasepool {
        ClipperExporter *e = (__bridge_transfer ClipperExporter *)p;
        atomic_store(&e->stopped, true);
        for (ClipperShot *s in e->shots) [s.work waitUntilCompleted];
        [e->shots removeAllObjects];
        if (e->encoder) VTCompressionSessionCompleteFrames(e->encoder, kCMTimeInvalid);
        if (e->writer.status == AVAssetWriterStatusWriting) [e->writer cancelWriting];
    }
}
