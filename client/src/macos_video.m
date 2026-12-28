// ScreenCaptureKit supplies IOSurface-backed pixel buffers directly to
// VideoToolbox. Only one latest frame is retained while the encoder is busy.
#import <Foundation/Foundation.h>
#include <time.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <VideoToolbox/VideoToolbox.h>
#import <CoreGraphics/CoreGraphics.h>

static uint64_t nowUs(void) { return clock_gettime_nsec_np(CLOCK_UPTIME_RAW)/1000; }
static void appendNAL(NSMutableData *out, const uint8_t *p, size_t n) {
    const uint8_t prefix[]={0,0,0,1};
    [out appendBytes:prefix length:4];
    [out appendBytes:p length:n];
}
API_AVAILABLE(macos(12.3))
@interface YLScreen : NSObject <SCStreamOutput> {
@public
    CVPixelBufferRef latest;
    VTCompressionSessionRef encoder;
    uint64_t last,seq;
    uint32_t fps;
    BOOL fresh;
}
@property(nonatomic,strong) SCStream *stream;
@property(nonatomic,strong) NSMutableData *packet;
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
        fresh=YES;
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
        const uint8_t *param;size_t size,count;int length;
        if(CMVideoFormatDescriptionGetH264ParameterSetAtIndex(fmt,0,&param,&size,&count,&length) || length!=4) return;
        NSArray *atts=(__bridge NSArray *)CMSampleBufferGetSampleAttachmentsArray(sample,false);
        if(!atts.count || ![atts.firstObject[(__bridge NSString *)kCMSampleAttachmentKey_NotSync] boolValue]){
            for(size_t i=0;i<count;i++){
                if(CMVideoFormatDescriptionGetH264ParameterSetAtIndex(fmt,i,&param,&size,NULL,NULL)) return;
                appendNAL(packet,param,size);
            }
        }
        CMBlockBufferRef block=CMSampleBufferGetDataBuffer(sample);
        if(!block) return;
        size_t n=CMBlockBufferGetDataLength(block);
        NSMutableData *raw=[NSMutableData dataWithLength:n];
        if(CMBlockBufferCopyDataBytes(block,0,n,raw.mutableBytes)) return;
        const uint8_t *p=raw.bytes;
        while(n>=4){
            uint32_t len;
            memcpy(&len,p,4);len=CFSwapInt32BigToHost(len);
            if(!len || len>n-4){[packet setLength:0];return;}
            appendNAL(packet,p+4,len);
            p+=4+len;n-=4+len;
        }
    }
}
static bool setVT(VTCompressionSessionRef enc,CFStringRef key,id value) {
    return VTSessionSetProperty(enc,key,(__bridge CFTypeRef)value)==noErr;
}
void *yl_encoder_open(uint32_t display,uint32_t width,uint32_t fps,uint32_t quality,uint32_t *info) {
    @autoreleasepool {
        if(@available(macOS 12.3,*)) {
            dispatch_semaphore_t ready=dispatch_semaphore_create(0);
            __block SCDisplay *target=nil;
            [SCShareableContent getShareableContentExcludingDesktopWindows:NO onScreenWindowsOnly:YES completionHandler:^(SCShareableContent *content,NSError *error){
                for(SCDisplay *d in content.displays) if(d.displayID==display){target=d;break;}
                dispatch_semaphore_signal(ready);
            }];
            if(dispatch_semaphore_wait(ready,dispatch_time(DISPATCH_TIME_NOW,750*NSEC_PER_MSEC)) || !target) return NULL;
            CGDisplayModeRef mode=CGDisplayCopyDisplayMode(display);
            if(!mode) return NULL;
            size_t sw=CGDisplayModeGetPixelWidth(mode),sh=CGDisplayModeGetPixelHeight(mode);
            CGDisplayModeRelease(mode);
            if(!sw || !sh) return NULL;
            uint32_t w=(uint32_t)MIN(width,sw)&~1u,h=(uint32_t)(sh*w/sw)&~1u;
            if(w<64 || h<64 || h>8192 || w*h>12000000) return NULL;
            YLScreen *s=[YLScreen new];
            s->fps=fps;
            NSDictionary *spec=@{(__bridge NSString *)kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder:@YES};
            if(VTCompressionSessionCreate(NULL,w,h,kCMVideoCodecType_H264,(__bridge CFDictionaryRef)spec,NULL,NULL,compressed,NULL,&s->encoder)) return NULL;
            VTCompressionSessionRef e=s->encoder;
            uint64_t bps=MIN(80000000ull,MAX(1000000ull,(uint64_t)w*h*fps*quality/500));
            if(!setVT(e,kVTCompressionPropertyKey_RealTime,@YES) ||
               !setVT(e,kVTCompressionPropertyKey_AllowFrameReordering,@NO) ||
               !setVT(e,kVTCompressionPropertyKey_ProfileLevel,(__bridge NSString *)kVTProfileLevel_H264_High_AutoLevel) ||
               !setVT(e,kVTCompressionPropertyKey_AverageBitRate,@(bps))) return NULL;
            setVT(e,kVTCompressionPropertyKey_ExpectedFrameRate,@(fps));
            setVT(e,kVTCompressionPropertyKey_MaxKeyFrameInterval,@(fps));
            setVT(e,kVTCompressionPropertyKey_MaxFrameDelayCount,@0);
            setVT(e,kVTCompressionPropertyKey_YCbCrMatrix,(__bridge NSString *)kCVImageBufferYCbCrMatrix_ITU_R_709_2);
            if(VTCompressionSessionPrepareToEncodeFrames(e)) return NULL;
            SCStreamConfiguration *cfg=[SCStreamConfiguration new];
            cfg.width=w;cfg.height=h;cfg.queueDepth=3;cfg.showsCursor=YES;
            cfg.minimumFrameInterval=CMTimeMake(1,fps);
            cfg.pixelFormat=kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange;
            cfg.colorMatrix=kCGDisplayStreamYCbCrMatrix_ITU_R_709_2;
            SCContentFilter *filter=[[SCContentFilter alloc] initWithDisplay:target excludingWindows:@[]];
            s.stream=[[SCStream alloc] initWithFilter:filter configuration:cfg delegate:nil];
            dispatch_queue_t queue=dispatch_queue_create("io.yuanlian.video",DISPATCH_QUEUE_SERIAL);
            if(![s.stream addStreamOutput:s type:SCStreamOutputTypeScreen sampleHandlerQueue:queue error:nil]) return NULL;
            __block BOOL ok=NO;
            SCStream *stream=s.stream;
            [stream startCaptureWithCompletionHandler:^(NSError *error){
                ok=(error==nil);
                dispatch_semaphore_signal(ready);
            }];
            if(dispatch_semaphore_wait(ready,dispatch_time(DISPATCH_TIME_NOW,900*NSEC_PER_MSEC)) || !ok){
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
            uint64_t t=nowUs();
            CVPixelBufferRef image;
            @synchronized(s){
                if(!s->latest || (!s->fresh && t-s->last<400000)) return 0;
                s->fresh=NO;
                image=CVPixelBufferRetain(s->latest);
            }
            times[0]=(uint32_t)(nowUs()-t);
            t=nowUs();
            s.packet=[NSMutableData data];
            CMTime pts=CMTimeMake(s->seq++,s->fps);
            OSStatus err=VTCompressionSessionEncodeFrame(s->encoder,image,pts,CMTimeMake(1,s->fps),NULL,(__bridge void *)s.packet,NULL);
            CVPixelBufferRelease(image);
            if(err || VTCompressionSessionCompleteFrames(s->encoder,kCMTimeInvalid) || !s.packet.length) return -1;
            s->last=nowUs();times[1]=(uint32_t)(s->last-t);
            *data=s.packet.bytes;
            return (int)s.packet.length;
        }
        return -1;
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
    uint32_t w,h;
    VTDecompressionSessionRef decoder;
    CMVideoFormatDescriptionRef fmt;
    uint8_t *dst;
    int result;
} YLDecoder;
static void decompressed(void *ref,void *ctx,OSStatus status,VTDecodeInfoFlags flags,CVImageBufferRef image,CMTime pts,CMTime duration) {
    YLDecoder *d=ref;
    if(status || !image || CVPixelBufferGetWidth(image)!=d->w || CVPixelBufferGetHeight(image)!=d->h ||
       CVPixelBufferGetPixelFormatType(image)!=kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange ||
       CVPixelBufferLockBaseAddress(image,kCVPixelBufferLock_ReadOnly)) { d->result=-1;return; }
    uint8_t *out=d->dst;
    for(int i=0;i<2;i++){
        const uint8_t *row=CVPixelBufferGetBaseAddressOfPlane(image,i);
        size_t stride=CVPixelBufferGetBytesPerRowOfPlane(image,i);
        for(uint32_t y=0;y<(d->h>>i);y++,row+=stride,out+=d->w) memcpy(out,row,d->w);
    }
    CVPixelBufferUnlockBaseAddress(image,kCVPixelBufferLock_ReadOnly);
    d->result=1;
}
void *yl_decoder_open(uint32_t w,uint32_t h){
    YLDecoder *d=calloc(1,sizeof(*d));
    if(d){d->w=w;d->h=h;}
    return d;
}
static size_t startCode(const uint8_t *p,size_t pos,size_t end){
    while(pos+3<=end){
        if(!p[pos] && !p[pos+1] && (p[pos+2]==1 || (!p[pos+2] && pos+3<end && p[pos+3]==1))) return pos;
        ++pos;
    }
    return end;
}
int yl_decode(void *ref,const uint8_t *p,uint32_t n,uint8_t *out){
    @autoreleasepool {
        YLDecoder *d=ref;
        const uint8_t *params[2]={NULL,NULL};size_t sizes[2]={0,0};
        NSMutableData *avcc=[NSMutableData dataWithCapacity:n];
        for(size_t i=startCode(p,0,n);i<n;){
            size_t begin=i+(p[i+2]==1?3:4);
            i=startCode(p,begin,n);
            if(i<=begin) return -1;
            uint8_t type=p[begin]&31;
            if(type==7 || type==8){params[type-7]=p+begin;sizes[type-7]=i-begin;continue;}
            uint32_t len=CFSwapInt32HostToBig((uint32_t)(i-begin));
            [avcc appendBytes:&len length:4];
            [avcc appendBytes:p+begin length:i-begin];
        }
        if(!d->decoder){
            if(!params[0] || !params[1] || CMVideoFormatDescriptionCreateFromH264ParameterSets(NULL,2,params,sizes,4,&d->fmt)) return -1;
            CMVideoDimensions size=CMVideoFormatDescriptionGetDimensions(d->fmt);
            if(size.width!=d->w || size.height!=d->h) return -1;
            NSDictionary *spec=@{(__bridge NSString *)kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder:@YES};
            NSDictionary *attrs=@{(__bridge NSString *)kCVPixelBufferPixelFormatTypeKey:@(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange)};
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
    free(d);
}
