// Synthetic 1080p60 NV12. Preserve actual access-unit boundaries for Windows.
#import "../client/src/macos_video.m"
#include <assert.h>
#include <stdio.h>

int main(void) {
    @autoreleasepool {
        VTCompressionSessionRef encoder=NULL;
        const int w=1920,h=1080;
        NSDictionary *spec=@{(__bridge NSString *)kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder:@YES};
        assert(!VTCompressionSessionCreate(NULL,w,h,kCMVideoCodecType_H264,(__bridge CFDictionaryRef)spec,NULL,NULL,NULL,NULL,&encoder));
        assert(setVT(encoder,kVTCompressionPropertyKey_RealTime,@YES));
        assert(setVT(encoder,kVTCompressionPropertyKey_AllowFrameReordering,@NO));
        assert(setVT(encoder,kVTCompressionPropertyKey_ProfileLevel,(__bridge NSString *)kVTProfileLevel_H264_High_AutoLevel));
        assert(setVT(encoder,kVTCompressionPropertyKey_AverageBitRate,@15000000));
        setVT(encoder,kVTCompressionPropertyKey_ExpectedFrameRate,@60);
        setVT(encoder,kVTCompressionPropertyKey_MaxKeyFrameInterval,@60);
        setVT(encoder,kVTCompressionPropertyKey_MaxFrameDelayCount,@1);
        setVT(encoder,kVTCompressionPropertyKey_YCbCrMatrix,(__bridge NSString *)kCVImageBufferYCbCrMatrix_ITU_R_709_2);
        assert(!VTCompressionSessionPrepareToEncodeFrames(encoder));
        CFBooleanRef hardware=NULL;
        VTSessionCopyProperty(encoder,kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder,NULL,&hardware);
        fprintf(stderr,"VideoToolbox hardware: %d\n",hardware && CFBooleanGetValue(hardware));
        if(hardware) CFRelease(hardware);
        YLScreen *screen=[YLScreen new];
        screen->encoder=encoder;
        screen->frameReady=dispatch_semaphore_create(0);
        screen->fps=60;
        screen.pending=[NSMutableArray arrayWithCapacity:2];
        void *decoder=yl_decoder_open(w,h,1);
        uint8_t *buf=malloc(w*h*3/2);
        int decoded=0;
        uint64_t started=nowUs();
        for (int i=0;i<60;i++) @autoreleasepool {
            CVPixelBufferRef image=NULL;
            NSDictionary *attrs=@{(__bridge NSString *)kCVPixelBufferIOSurfacePropertiesKey:@{}};
            assert(!CVPixelBufferCreate(NULL,w,h,kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,(__bridge CFDictionaryRef)attrs,&image));
            assert(!CVPixelBufferLockBaseAddress(image,0));
            for (int plane=0;plane<2;plane++) {
                uint8_t *bytes=CVPixelBufferGetBaseAddressOfPlane(image,plane);
                size_t pitch=CVPixelBufferGetBytesPerRowOfPlane(image,plane);
                for (int y=0;y<(h>>plane);y++) {
                    memset(bytes,plane?128:32,w);
                    if(!plane) memset(bytes+i*30,210,96);
                    bytes+=pitch;
                }
            }
            CVPixelBufferUnlockBaseAddress(image,0);
            if(screen->latest) CVPixelBufferRelease(screen->latest);
            screen->latest=image;
            screen->fresh=YES;
            const uint8_t *packet=NULL;
            uint32_t times[2];
            int size=0;
            if(i==30) assert(yl_encoder_rate((__bridge void *)screen,8000000));
            for(int tries=0;tries<6 && !size;tries++)
                size=yl_encoder_next((__bridge void *)screen,&packet,times);
            assert(size>0);
            uint32_t len=CFSwapInt32HostToBig((uint32_t)size);
            fwrite(&len,sizeof(len),1,stdout);
            fwrite(packet,size,1,stdout);
            int status=yl_decode(decoder,packet,size,NULL);
            assert(status>=0);
            if(status>0) {
                CVPixelBufferRef surface=yl_take_surface(decoder);
                assert(surface && CVPixelBufferGetIOSurface(surface));
                assert(yl_surface_copy(surface,buf));
                assert(buf[(h/2)*w+i*30+48]>140);
                yl_surface_release(surface);
                decoded++;
            }
        }
        fprintf(stderr,"Mac synthetic roundtrip: %d frames, %llu us\n",decoded,(unsigned long long)(nowUs()-started));
        assert(decoded==60);
        yl_decoder_close(decoder);
        free(buf);
    }
}
