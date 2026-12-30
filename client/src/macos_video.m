// ScreenCaptureKit supplies IOSurface-backed pixel buffers directly to
// VideoToolbox. Only one latest frame is retained while the encoder is busy.
#import <Foundation/Foundation.h>
#include <time.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <VideoToolbox/VideoToolbox.h>
#import <CoreGraphics/CoreGraphics.h>
#define GL_SILENCE_DEPRECATION
#import <OpenGL/gl3.h>
#import <OpenGL/CGLIOSurface.h>

static uint64_t nowUs(void) { return clock_gettime_nsec_np(CLOCK_UPTIME_RAW)/1000; }
static void appendNAL(NSMutableData *out, const uint8_t *p, size_t n) {
    const uint8_t prefix[]={0,0,0,1};
    [out appendBytes:prefix length:4];
    [out appendBytes:p length:n];
}
// The worker owns the order of submitted frames. Completion blocks only
// publish a result to their own slot and signal the worker.
@interface YLEncoded : NSObject {
@public
    uint64_t started;
    uint32_t captureUs, encodeUs;
}
@property(nonatomic,strong) NSMutableData *bytes;
@property(atomic) BOOL complete;
@end
@implementation YLEncoded
@end

API_AVAILABLE(macos(12.3))
@interface YLScreen : NSObject <SCStreamOutput> {
@public
    CVPixelBufferRef latest;
    VTCompressionSessionRef encoder;
    uint64_t last,seq,lastKey;
    uint32_t fps;
    BOOL fresh;
    dispatch_semaphore_t frameReady;
}
@property(nonatomic,strong) SCStream *stream;
@property(nonatomic,strong) NSMutableData *packet;
@property(nonatomic,strong) NSMutableArray<YLEncoded *> *pending;
@end
@implementation YLScreen
- (void)stream:(SCStream *)stream didOutputSampleBuffer:(CMSampleBufferRef)sample ofType:(SCStreamOutputType)type {
    if(type!=SCStreamOutputTypeScreen || !CMSampleBufferIsValid(sample)) return;
    NSArray *a=(__bridge NSArray *)CMSampleBufferGetSampleAttachmentsArray(sample,false);
    if(a.count && [a.firstObject[SCStreamFrameInfoStatus] integerValue]!=SCFrameStatusComplete) return;
    CVPixelBufferRef image=CMSampleBufferGetImageBuffer(sample);
    if(!image) return;
    @synchronized(self) {
        if(latest) CVPixelBufferRelease(latest);
        latest=CVPixelBufferRetain(image);
        if(!fresh) {
            fresh=YES;
            dispatch_semaphore_signal(frameReady);
        }
    }
}
- (void)dealloc {
    if(encoder){VTCompressionSessionInvalidate(encoder); CFRelease(encoder);}
    if(latest) CVPixelBufferRelease(latest);
}
@end

static void compressed(void *ref,void *ctx,OSStatus status,VTEncodeInfoFlags flags,CMSampleBufferRef sample) {
    @autoreleasepool {
        if(status || !sample || !CMSampleBufferDataIsReady(sample)) return;
        NSMutableData *packet=(__bridge NSMutableData *)ctx;
        CMFormatDescriptionRef fmt=CMSampleBufferGetFormatDescription(sample);
        CMVideoCodecType codec=CMFormatDescriptionGetMediaSubType(fmt);
        CMBlockBufferRef block=CMSampleBufferGetDataBuffer(sample);
        if(!block) return;
        size_t n=CMBlockBufferGetDataLength(block);
        NSMutableData *raw=[NSMutableData dataWithLength:n];
        if(CMBlockBufferCopyDataBytes(block,0,n,raw.mutableBytes)) return;
        const uint8_t *p=raw.bytes;
        if(codec=='av01'){
            // A sync sample may carry its sequence header only in av1C.
            NSArray *attachments=(__bridge NSArray *)CMSampleBufferGetSampleAttachmentsArray(sample,false);
            if(![attachments.firstObject[(__bridge NSString *)kCMSampleAttachmentKey_NotSync] boolValue]){
                NSDictionary *atoms=(__bridge NSDictionary *)CMFormatDescriptionGetExtension(fmt,kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms);
                NSData *config=atoms[@"av1C"];
                if([config isKindOfClass:NSData.class] && config.length>4)
                    [packet appendBytes:(const uint8_t *)config.bytes+4 length:config.length-4];
            }
            [packet appendData:raw];
            return;
        }
        BOOL hevc=codec==kCMVideoCodecType_HEVC;
        const uint8_t *param;size_t size,count;int length;
        __typeof__(&CMVideoFormatDescriptionGetH264ParameterSetAtIndex) getParam=hevc?
            CMVideoFormatDescriptionGetHEVCParameterSetAtIndex:CMVideoFormatDescriptionGetH264ParameterSetAtIndex;
        if(getParam(fmt,0,&param,&size,&count,&length) || (length!=1 && length!=2 && length!=4)) return;
        BOOL picture=NO,idr=NO;
        NSUInteger headerOffset=0;
        while(n>=(size_t)length){
            uint32_t len=0;
            for(int j=0;j<length;j++) len=(len<<8)|p[j];
            p+=length;n-=length;
            if(!len || len>n){[packet setLength:0];return;}
            uint8_t type=hevc?(p[0]>>1)&63:p[0]&31;
            // The sync attachment alone cannot guarantee an IDR with headers.
            if((hevc?(type>=16 && type<=21):type==5) && !idr){
                BOOL vps=!hevc,sps=NO,pps=NO;
                NSMutableData *headers=[NSMutableData data];
                for(size_t i=0;i<count;i++){
                    if(getParam(fmt,i,&param,&size,NULL,NULL) || !size){
                        [packet setLength:0];return;
                    }
                    uint8_t kind=hevc?(param[0]>>1)&63:param[0]&31;
                    if(hevc && kind==32)vps=YES;
                    if(kind==(hevc?33:7))sps=YES;
                    if(kind==(hevc?34:8))pps=YES;
                    appendNAL(headers,param,size);
                }
                if(!vps || !sps || !pps){[packet setLength:0];return;}
                // Parameter sets must precede any SEI referencing them.
                [packet replaceBytesInRange:NSMakeRange(headerOffset,0)
                                  withBytes:headers.bytes length:headers.length];
                idr=YES;
            }
            if(hevc?type<=31:(type>=1 && type<=5)) picture=YES;
            appendNAL(packet,p,len);
            if(type==(hevc?35:9)) headerOffset=packet.length;
            p+=len;n-=len;
        }
        if(n || !picture) [packet setLength:0];
    }
}
static bool setVT(VTCompressionSessionRef enc,CFStringRef key,id value) {
    return VTSessionSetProperty(enc,key,(__bridge CFTypeRef)value)==noErr;
}
API_AVAILABLE(macos(12.3))
static SCStreamConfiguration *screenConfiguration(uint32_t w,uint32_t h,uint32_t fps,uint32_t captureCursor) {
    SCStreamConfiguration *cfg=[SCStreamConfiguration new];
    cfg.width=w;cfg.height=h;cfg.queueDepth=3;
    // Only affect the video, never hide the Mac user's system cursor.
    cfg.showsCursor=(captureCursor != 0);
    // Allow a nominal 60 Hz display running at 59.94 Hz.
    cfg.minimumFrameInterval=CMTimeMake(1000,1001*fps);
    cfg.pixelFormat=kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange;
    cfg.colorMatrix=kCGDisplayStreamYCbCrMatrix_ITU_R_709_2;
    return cfg;
}
uint32_t yl_video_codecs(void){
    uint32_t mask=VTIsHardwareDecodeSupported(kCMVideoCodecType_HEVC)?1:0;
    if(@available(macOS 14.0,*)){
        if(VTIsHardwareDecodeSupported('av01')) mask|=2;
    }
    return mask;
}
void *yl_encoder_open(uint32_t display,uint32_t width,uint32_t fps,uint32_t quality,uint32_t captureCursor,uint32_t codec,uint32_t *info) {
    @autoreleasepool {
        // On failure distinguish ScreenCaptureKit setup from VideoToolbox.
        info[2]=2;
        if(@available(macOS 12.3,*)) {
            dispatch_semaphore_t ready=dispatch_semaphore_create(0);
            __block SCDisplay *target=nil;
            __block NSArray<SCWindow *> *localPanels=@[];
            [SCShareableContent getShareableContentExcludingDesktopWindows:NO onScreenWindowsOnly:YES completionHandler:^(SCShareableContent *content,NSError *error){
                NSMutableArray<SCWindow *> *panels=[NSMutableArray array];
                for(SCWindow *w in content.windows) {
                    if(w.owningApplication.processID==NSProcessInfo.processInfo.processIdentifier &&
                       [w.title isEqualToString:@"远联 · 本机隐私屏"]) [panels addObject:w];
                }
                localPanels=[panels copy];
                for(SCDisplay *d in content.displays) if(d.displayID==display){target=d;break;}
                dispatch_semaphore_signal(ready);
            }];
            if(dispatch_semaphore_wait(ready,dispatch_time(DISPATCH_TIME_NOW,1200*NSEC_PER_MSEC)) || !target) return NULL;
            CGDisplayModeRef mode=CGDisplayCopyDisplayMode(display);
            if(!mode) return NULL;
            size_t sw=CGDisplayModeGetPixelWidth(mode),sh=CGDisplayModeGetPixelHeight(mode);
            CGDisplayModeRelease(mode);
            if(!sw || !sh) return NULL;
            uint32_t w=(uint32_t)MIN(width,sw)&~1u,h=(uint32_t)(sh*w/sw)&~1u;
            if(w<64 || h<64 || h>8192 || w*h>12000000) return NULL;
            YLScreen *s=[YLScreen new];
            s->frameReady=dispatch_semaphore_create(0);
            s.pending=[NSMutableArray arrayWithCapacity:2];
            s->fps=fps;
            info[2]=0;
            NSDictionary *spec=@{(__bridge NSString *)kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder:@YES};
            CMVideoCodecType format=codec==2?'av01':codec==1?kCMVideoCodecType_HEVC:kCMVideoCodecType_H264;
            if(VTCompressionSessionCreate(NULL,w,h,format,(__bridge CFDictionaryRef)spec,NULL,NULL,NULL,NULL,&s->encoder)) return NULL;
            VTCompressionSessionRef e=s->encoder;
            uint64_t bps=MIN(80000000ull,MAX(1000000ull,(uint64_t)w*h*fps*quality/500));
            if(!setVT(e,kVTCompressionPropertyKey_RealTime,@YES) ||
               !setVT(e,kVTCompressionPropertyKey_AllowFrameReordering,@NO) ||
               (codec!=2 && !setVT(e,kVTCompressionPropertyKey_ProfileLevel,(__bridge NSString *)(codec?kVTProfileLevel_HEVC_Main_AutoLevel:kVTProfileLevel_H264_High_AutoLevel))) ||
               !setVT(e,kVTCompressionPropertyKey_AverageBitRate,@(bps))) return NULL;
            setVT(e,kVTCompressionPropertyKey_ExpectedFrameRate,@(fps));
            setVT(e,kVTCompressionPropertyKey_MaxKeyFrameInterval,@(fps));
            setVT(e,kVTCompressionPropertyKey_MaxFrameDelayCount,@1);
            setVT(e,kVTCompressionPropertyKey_YCbCrMatrix,(__bridge NSString *)kCVImageBufferYCbCrMatrix_ITU_R_709_2);
            if(VTCompressionSessionPrepareToEncodeFrames(e)) return NULL;
            info[2]=2;
            SCStreamConfiguration *cfg=screenConfiguration(w,h,fps,captureCursor);
            SCContentFilter *filter=[[SCContentFilter alloc] initWithDisplay:target excludingWindows:localPanels];
            s.stream=[[SCStream alloc] initWithFilter:filter configuration:cfg delegate:nil];
            dispatch_queue_t queue=dispatch_queue_create("io.yuanlian.video",DISPATCH_QUEUE_SERIAL);
            if(![s.stream addStreamOutput:s type:SCStreamOutputTypeScreen sampleHandlerQueue:queue error:nil]) return NULL;
            __block BOOL ok=NO;
            SCStream *stream=s.stream;
            [stream startCaptureWithCompletionHandler:^(NSError *error){
                ok=(error==nil);
                dispatch_semaphore_signal(ready);
            }];
            if(dispatch_semaphore_wait(ready,dispatch_time(DISPATCH_TIME_NOW,1200*NSEC_PER_MSEC)) || !ok){
                [stream stopCaptureWithCompletionHandler:nil];
                [stream removeStreamOutput:s type:SCStreamOutputTypeScreen error:nil];
                return NULL;
            }
            info[0]=w;info[1]=h;info[2]=2;
            return (__bridge_retained void *)s;
        }
        return NULL;
    }
}
int yl_encoder_next(void *ref,const uint8_t **data,uint32_t *times){
    @autoreleasepool {
        if(@available(macOS 12.3,*)){
            YLScreen *s=(__bridge YLScreen *)ref;
            // The screen and the encoder share a wake-up semaphore. Never
            // wait for a full encoder drain on each frame of an active desktop.
            dispatch_time_t until=dispatch_time(DISPATCH_TIME_NOW,20*NSEC_PER_MSEC);
            // A completion may already be visible before the wait. Consume
            // those notifications before inspecting the authoritative slots.
            while(dispatch_semaphore_wait(s->frameReady,DISPATCH_TIME_NOW)==0) {}
            for(;;) {
                YLEncoded *first=s.pending.firstObject;
                if(first.complete) {
                    [s.pending removeObjectAtIndex:0];
                    if(!first.bytes.length) return -1;
                    s.packet=first.bytes;
                    times[0]=first->captureUs;
                    times[1]=first->encodeUs;
                    *data=s.packet.bytes;
                    return (int)s.packet.length;
                }
                uint64_t t=nowUs();
                CVPixelBufferRef image=NULL;
                if(s.pending.count<2) {
                    @synchronized(s){
                        if(s->latest && (s->fresh || t-s->last>=400000)) {
                            s->fresh=NO;
                            image=CVPixelBufferRetain(s->latest);
                        }
                    }
                }
                if(!image) {
                    if(first && t-first->started>40000) {
                        if(VTCompressionSessionCompleteFrames(s->encoder,kCMTimeInvalid) || !first.complete) return -1;
                        continue;
                    }
                    if(dispatch_semaphore_wait(s->frameReady,until)) return 0;
                    continue;
                }
                YLEncoded *job=[YLEncoded new];
                job->started=nowUs();
                job->captureUs=(uint32_t)(job->started-t);
                job.bytes=[NSMutableData data];
                CMTime pts=CMTimeMake(s->seq++,s->fps);
                BOOL force=!s->lastKey || t-s->lastKey>=1000000;
                NSDictionary *props=force ? @{(__bridge NSString *)kVTEncodeFrameOptionKey_ForceKeyFrame:@YES} : nil;
                dispatch_semaphore_t wake=s->frameReady;
                OSStatus err=VTCompressionSessionEncodeFrameWithOutputHandler(s->encoder,image,pts,CMTimeMake(1,s->fps),
                    (__bridge CFDictionaryRef)props,NULL,^(OSStatus status,VTEncodeInfoFlags flags,CMSampleBufferRef sample){
                        compressed(NULL,(__bridge void *)job.bytes,status,flags,sample);
                        job->encodeUs=(uint32_t)(nowUs()-job->started);
                        job.complete=YES;
                        dispatch_semaphore_signal(wake);
                    });
                CVPixelBufferRelease(image);
                if(err) return -1;
                [s.pending addObject:job];
                if(force) s->lastKey=t;
                s->last=t;
            }
        }
        return -1;
    }
}
int yl_encoder_rate(void *ref,uint32_t bps){
    @autoreleasepool {
        if(@available(macOS 12.3,*)){
            YLScreen *s=(__bridge YLScreen *)ref;
            return setVT(s->encoder,kVTCompressionPropertyKey_AverageBitRate,@(bps));
        }
        return 0;
    }
}
void yl_encoder_close(void *ref){
    @autoreleasepool {
        if(@available(macOS 12.3,*)){
            YLScreen *s=(__bridge_transfer YLScreen *)ref;
            [s.stream removeStreamOutput:s type:SCStreamOutputTypeScreen error:nil];
            [s.stream stopCaptureWithCompletionHandler:nil];
            s.stream=nil;
        }
    }
}

typedef struct {
    uint32_t w,h,cpu,codec;
    VTDecompressionSessionRef decoder;
    CMVideoFormatDescriptionRef fmt;
    uint8_t *dst;
    CVPixelBufferRef pending;
    int result;
} YLDecoder;
int yl_surface_copy(CVPixelBufferRef image,uint8_t *out) {
    if(CVPixelBufferLockBaseAddress(image,kCVPixelBufferLock_ReadOnly)) return 0;
    size_t w=CVPixelBufferGetWidth(image),h=CVPixelBufferGetHeight(image);
    for(int i=0;i<2;i++){
        const uint8_t *row=CVPixelBufferGetBaseAddressOfPlane(image,i);
        size_t stride=CVPixelBufferGetBytesPerRowOfPlane(image,i);
        for(size_t y=0;y<(h>>i);y++,row+=stride,out+=w) memcpy(out,row,w);
    }
    CVPixelBufferUnlockBaseAddress(image,kCVPixelBufferLock_ReadOnly);
    return 1;
}
static void decompressed(void *ref,void *ctx,OSStatus status,VTDecodeInfoFlags flags,CVImageBufferRef image,CMTime pts,CMTime duration) {
    YLDecoder *d=ref;
    if(status || !image || CVPixelBufferGetWidth(image)!=d->w || CVPixelBufferGetHeight(image)!=d->h ||
       CVPixelBufferGetPixelFormatType(image)!=kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange) {
        d->result=-1;return;
    }
    if(d->dst) d->result=yl_surface_copy(image,d->dst)?1:-1;
    else {
        if(d->pending) CVPixelBufferRelease(d->pending);
        d->pending=CVPixelBufferRetain(image);
        d->result=1;
    }
}
void *yl_take_surface(YLDecoder *d) {
    CVPixelBufferRef frame=d->pending;d->pending=NULL;return frame;
}
void yl_surface_release(CVPixelBufferRef frame) { CVPixelBufferRelease(frame); }

// CGL imports the two IOSurface planes directly. Retain the bound image
// until GL is finished with it so VideoToolbox cannot reuse it mid-draw.
typedef struct { CVPixelBufferRef image; GLsync fence; } YLBinding;
static void retire(YLBinding *binding) {
    if(binding->fence) {
        GLenum status=glClientWaitSync(binding->fence,GL_SYNC_FLUSH_COMMANDS_BIT,20000000);
        if(status==GL_TIMEOUT_EXPIRED || status==GL_WAIT_FAILED) glFinish();
        glDeleteSync(binding->fence);
        binding->fence=NULL;
    }
    if(binding->image) CVPixelBufferRelease(binding->image);
    binding->image=NULL;
}
int yl_gl_begin(YLBinding **state,CVPixelBufferRef image,unsigned y,unsigned uv,int changed) {
    CGLContextObj ctx=CGLGetCurrentContext();
    IOSurfaceRef surface=CVPixelBufferGetIOSurface(image);
    if(!ctx || !surface || IOSurfaceGetPlaneCount(surface)!=2) return 0;
    if(!*state) *state=calloc(1,sizeof(YLBinding));
    if(!*state) return 0;
    if(!changed && (*state)->image==image) return 1;
    retire(*state);
    for(int plane=0;plane<2;plane++){
        glActiveTexture(GL_TEXTURE0+plane);
        glBindTexture(GL_TEXTURE_RECTANGLE,plane?uv:y);
        CGLError err=CGLTexImageIOSurface2D(ctx,GL_TEXTURE_RECTANGLE,plane?GL_RG8:GL_R8,
            (GLsizei)CVPixelBufferGetWidthOfPlane(image,plane),
            (GLsizei)CVPixelBufferGetHeightOfPlane(image,plane),
            plane?GL_RG:GL_RED,GL_UNSIGNED_BYTE,surface,plane);
        if(err!=kCGLNoError) return 0;
    }
    (*state)->image=CVPixelBufferRetain(image);
    return 1;
}
void yl_gl_end(YLBinding *binding) {
    if(binding->fence) glDeleteSync(binding->fence);
    binding->fence=glFenceSync(GL_SYNC_GPU_COMMANDS_COMPLETE,0);
    if(!binding->fence) glFinish();
}
void yl_gl_close(YLBinding *binding) {
    if(binding){retire(binding);free(binding);}
}
void *yl_decoder_open(uint32_t w,uint32_t h,uint32_t cpu,uint32_t codec){
    if(codec>2 || (codec && cpu)) return NULL;
    YLDecoder *d=calloc(1,sizeof(*d));
    if(d){d->w=w;d->h=h;d->cpu=cpu;d->codec=codec;}
    return d;
}
static size_t startCode(const uint8_t *p,size_t pos,size_t end){
    while(pos+3<=end){
        if(!p[pos] && !p[pos+1] && (p[pos+2]==1 || (!p[pos+2] && pos+3<end && p[pos+3]==1))) return pos;
        ++pos;
    }
    return end;
}
// NVENC low-overhead AV1, Main 8-bit 4:2:0. Preserve the original
// sequence OBU in av1C. Reject unsupported timing syntax rather than
// guessing the operating point and handing VT a malformed descriptor.
static NSData *av1Configuration(const uint8_t *p,size_t n){
    for(size_t i=0;i<n;){
        size_t start=i;
        uint8_t header=p[i++];
        if((header&0x83)!=2)return nil;
        if(header&4)i++;
        uint64_t len=0;
        for(unsigned j=0;;j++){
            if(j>=8 || i>=n)return nil;
            uint8_t b=p[i++];
            len|=(uint64_t)(b&127)<<(7*j);
            if(!(b&128))break;
        }
        if(len>n-i)return nil;
        if(((header>>3)&15)==1){
            if(len<4 || (p[i]&0xfc))return nil;
            uint8_t level=p[i+3]>>3;
            uint8_t tier=level>7 && (p[i+3]&4)?0x80:0;
            uint8_t prefix[]={0x81,level,(uint8_t)(tier|0x0c),0};
            NSMutableData *config=[NSMutableData dataWithBytes:prefix length:4];
            [config appendBytes:p+start length:i-start+len];
            return config;
        }
        i+=len;
    }
    return nil;
}
int yl_decode(void *ref,const uint8_t *p,uint32_t n,uint8_t *out){
    @autoreleasepool {
        YLDecoder *d=ref;
        BOOL hevc=d->codec==1,av1=d->codec==2;
        const uint8_t *params[3]={0};size_t sizes[3]={0};
        uint8_t first=hevc?32:7;
        NSMutableData *avcc=[NSMutableData dataWithCapacity:n];
        if(av1)[avcc appendBytes:p length:n];
        else for(size_t i=startCode(p,0,n);i<n;){
            size_t begin=i+(p[i+2]==1?3:4);
            i=startCode(p,begin,n);
            if(i<=begin) return -1;
            uint8_t type=hevc?(p[begin]>>1)&63:p[begin]&31;
            if(type>=first && type<first+(hevc?3:2)){
                params[type-first]=p+begin;sizes[type-first]=i-begin;continue;
            }
            uint32_t len=CFSwapInt32HostToBig((uint32_t)(i-begin));
            [avcc appendBytes:&len length:4];
            [avcc appendBytes:p+begin length:i-begin];
        }
        if(!d->decoder){
            if(av1){
                NSData *config=av1Configuration(p,n);
                if(!config)return -1;
                NSDictionary *ext=@{(__bridge NSString *)kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms:@{@"av1C":config}};
                if(CMVideoFormatDescriptionCreate(NULL,'av01',d->w,d->h,(__bridge CFDictionaryRef)ext,&d->fmt))return -1;
            }else if(hevc){
                if(!params[0] || !params[1] || !params[2] ||
                   CMVideoFormatDescriptionCreateFromHEVCParameterSets(NULL,3,params,sizes,4,NULL,&d->fmt))return -1;
            }else if(!params[0] || !params[1] || CMVideoFormatDescriptionCreateFromH264ParameterSets(NULL,2,params,sizes,4,&d->fmt)) return -1;
            CMVideoDimensions size=CMVideoFormatDescriptionGetDimensions(d->fmt);
            if(size.width!=d->w || size.height!=d->h) return -1;
            NSDictionary *spec=d->cpu
                ? @{(__bridge NSString *)kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder:@NO}
                : @{(__bridge NSString *)kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder:@YES};
            NSDictionary *attrs=@{(__bridge NSString *)kCVPixelBufferPixelFormatTypeKey:@(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange),
                (__bridge NSString *)kCVPixelBufferIOSurfacePropertiesKey:@{}};
            VTDecompressionOutputCallbackRecord cb={decompressed,d};
            if(VTDecompressionSessionCreate(NULL,d->fmt,(__bridge CFDictionaryRef)spec,(__bridge CFDictionaryRef)attrs,&cb,&d->decoder)) return -1;
            VTSessionSetProperty(d->decoder,kVTDecompressionPropertyKey_RealTime,kCFBooleanTrue);
        }
        if(!avcc.length) return -1;
        CMBlockBufferRef block=NULL;
        if(CMBlockBufferCreateWithMemoryBlock(NULL,NULL,avcc.length,NULL,NULL,0,avcc.length,0,&block)) return -1;
        OSStatus err=CMBlockBufferReplaceDataBytes(avcc.bytes,block,0,avcc.length);
        CMSampleBufferRef sample=NULL;
        size_t len=avcc.length;
        if(!err) err=CMSampleBufferCreateReady(NULL,block,d->fmt,1,0,NULL,1,&len,&sample);
        CFRelease(block);
        if(err) return -1;
        d->dst=out;d->result=0;
        err=VTDecompressionSessionDecodeFrame(d->decoder,sample,0,NULL,NULL);
        CFRelease(sample);
        if(VTDecompressionSessionWaitForAsynchronousFrames(d->decoder) || err) return -1;
        return d->result;
    }
}
void yl_decoder_close(void *ref){
    YLDecoder *d=ref;
    if(d->decoder){VTDecompressionSessionInvalidate(d->decoder);CFRelease(d->decoder);}
    if(d->fmt) CFRelease(d->fmt);
    if(d->pending) CVPixelBufferRelease(d->pending);
    free(d);
}
