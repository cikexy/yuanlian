// Synthetic 1080p60 NV12. Preserve actual access-unit boundaries for Windows.
#import "../client/src/macos_video.m"
#include <assert.h>
#include <stdio.h>

int main(void) {
    @autoreleasepool {
        VTCompressionSessionRef encoder=NULL;
        const int w=1920,h=1080;
        NSDictionary *spec=@{(__bridge NSString *)kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder:@YES};
        assert(!VTCompressionSessionCreate(NULL,w,h,kCMVideoCodecType_H264,(__bridge CFDictionaryRef)spec,NULL,NULL,compressed,NULL,&encoder));
        assert(setVT(encoder,kVTCompressionPropertyKey_RealTime,@YES));
        assert(setVT(encoder,kVTCompressionPropertyKey_AllowFrameReordering,@NO));
        assert(setVT(encoder,kVTCompressionPropertyKey_ProfileLevel,(__bridge NSString *)kVTProfileLevel_H264_High_AutoLevel));
        assert(setVT(encoder,kVTCompressionPropertyKey_AverageBitRate,@15000000));
        setVT(encoder,kVTCompressionPropertyKey_ExpectedFrameRate,@60);
        setVT(encoder,kVTCompressionPropertyKey_MaxKeyFrameInterval,@60);
        setVT(encoder,kVTCompressionPropertyKey_MaxFrameDelayCount,@0);
        setVT(encoder,kVTCompressionPropertyKey_YCbCrMatrix,(__bridge NSString *)kCVImageBufferYCbCrMatrix_ITU_R_709_2);
        assert(!VTCompressionSessionPrepareToEncodeFrames(encoder));
        CFBooleanRef hardware=NULL;
        VTSessionCopyProperty(encoder,kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder,NULL,&hardware);
        fprintf(stderr,"VideoToolbox hardware: %d\n",hardware && CFBooleanGetValue(hardware));
        if(hardware) CFRelease(hardware);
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
            NSMutableData *packet=[NSMutableData data];
            assert(!VTCompressionSessionEncodeFrame(encoder,image,CMTimeMake(i,60),CMTimeMake(1,60),NULL,(__bridge void *)packet,NULL));
            CVPixelBufferRelease(image);
            assert(!VTCompressionSessionCompleteFrames(encoder,kCMTimeInvalid));
            assert(packet.length>0);
            uint32_t len=CFSwapInt32HostToBig((uint32_t)packet.length);
            fwrite(&len,sizeof(len),1,stdout);
            fwrite(packet.bytes,packet.length,1,stdout);
        }
        VTCompressionSessionInvalidate(encoder);
        CFRelease(encoder);
    }
}
