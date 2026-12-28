// Synthetic 1080p60 NV12. Preserve actual access-unit boundaries for Windows.
#import "../client/src/macos_video.m"
#include <assert.h>
#include <stdio.h>

static void check_import(CVPixelBufferRef frame) {
    CGLPixelFormatAttribute attrs[]={kCGLPFAOpenGLProfile,
        (CGLPixelFormatAttribute)kCGLOGLPVersion_3_2_Core,(CGLPixelFormatAttribute)0};
    CGLPixelFormatObj fmt=NULL;
    CGLContextObj ctx=NULL;
    GLint count=0;
    if(CGLChoosePixelFormat(attrs,&fmt,&count)!=kCGLNoError || !fmt) return;
    CGLError err=CGLCreateContext(fmt,NULL,&ctx);
    CGLReleasePixelFormat(fmt);
    if(err!=kCGLNoError || !ctx) return;
    assert(CGLSetCurrentContext(ctx)==kCGLNoError);
    GLuint textures[2];glGenTextures(2,textures);
    YLBinding *binding=NULL;
    if(yl_gl_begin(&binding,frame,textures[0],textures[1],1)) {
        glActiveTexture(GL_TEXTURE0);
        glBindTexture(GL_TEXTURE_RECTANGLE,textures[0]);
        glTexParameteri(GL_TEXTURE_RECTANGLE,GL_TEXTURE_MIN_FILTER,GL_LINEAR);
        glTexParameteri(GL_TEXTURE_RECTANGLE,GL_TEXTURE_MAG_FILTER,GL_LINEAR);
        glTexParameteri(GL_TEXTURE_RECTANGLE,GL_TEXTURE_WRAP_S,GL_CLAMP_TO_EDGE);
        glTexParameteri(GL_TEXTURE_RECTANGLE,GL_TEXTURE_WRAP_T,GL_CLAMP_TO_EDGE);
        uint8_t *y=calloc(1920*1080,4);
        GLenum before=glGetError();
        glGetTexImage(GL_TEXTURE_RECTANGLE,0,GL_RGBA,GL_UNSIGNED_BYTE,y);
        int a=y[(540*1920+48)*4],b=y[(540*1920+600)*4];
        GLenum after=glGetError();
        fprintf(stderr,"IOSurface check: before=%x after=%x light=%d dark=%d\n",before,after,a,b);
        assert(after==GL_NO_ERROR && a>140 && b<100);
        free(y);
        yl_gl_end(binding);
        fprintf(stderr,"IOSurface texture pixels verified\n");
    } else fprintf(stderr,"IOSurface import unavailable, using NV12\n");
    yl_gl_close(binding);
    glDeleteTextures(2,textures);
    CGLSetCurrentContext(NULL);
    CGLReleaseContext(ctx);
}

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
                if(!i) check_import(surface);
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
