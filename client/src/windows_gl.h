// Used only from the active egui OpenGL context. Convert the decoder's
// NV12 texture to a GL-visible BGRA render target without CPU staging.
struct SharedOutput : Device {
    using Open=HANDLE (WINAPI*)(void*);
    using Close=BOOL (WINAPI*)(HANDLE);
    using Register=HANDLE (WINAPI*)(HANDLE,void*,GLuint,GLenum,GLenum);
    using Unregister=BOOL (WINAPI*)(HANDLE,HANDLE);
    using Lock=BOOL (WINAPI*)(HANDLE,GLint,HANDLE*);
    static PROC symbol(const char* name) {
        auto p=wglGetProcAddress(name);
        REQUIRE((uintptr_t)p>3 && (intptr_t)p!=-1);
        return p;
    }
    Close closeDevice=nullptr;
    Unregister unregisterObject=nullptr;
    Lock lock=nullptr,unlock=nullptr;
    HANDLE device=nullptr,object=nullptr;
    ComPtr<ID3D11Texture2D> rgba,shared;
    ComPtr<ID3D11VideoDevice> vd;
    ComPtr<ID3D11VideoContext> video;
    ComPtr<ID3D11VideoProcessorEnumerator> list;
    ComPtr<ID3D11VideoProcessor> processor;
    ComPtr<ID3D11VideoProcessorOutputView> output;
    ~SharedOutput() {
        if(object) unregisterObject(device,object);
        if(device) closeDevice(device);
    }
    void initOutput(const VideoSurface& src,GLuint name) {
        auto openDevice=(Open)symbol("wglDXOpenDeviceNV");
        auto registerObject=(Register)symbol("wglDXRegisterObjectNV");
        closeDevice=(Close)symbol("wglDXCloseDeviceNV");
        unregisterObject=(Unregister)symbol("wglDXUnregisterObjectNV");
        lock=(Lock)symbol("wglDXLockObjectsNV");
        unlock=(Lock)symbol("wglDXUnlockObjectsNV");
        dev=src.reader->dev;
        ctx=src.reader->ctx;
        HR(dev.As(&vd));HR(ctx.As(&video));
        device=openDevice(dev.Get());REQUIRE(device);
        D3D11_TEXTURE2D_DESC d{};
        d.Width=src.reader->w;d.Height=src.reader->h;
        d.MipLevels=d.ArraySize=d.SampleDesc.Count=1;
        d.Format=DXGI_FORMAT_B8G8R8A8_UNORM;
        d.BindFlags=D3D11_BIND_RENDER_TARGET|D3D11_BIND_SHADER_RESOURCE;
        HR(dev->CreateTexture2D(&d,nullptr,&rgba));
        D3D11_VIDEO_PROCESSOR_CONTENT_DESC content{};
        content.InputFrameFormat=D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE;
        content.InputFrameRate=content.OutputFrameRate={60,1};
        content.InputWidth=content.OutputWidth=d.Width;
        content.InputHeight=content.OutputHeight=d.Height;
        content.Usage=D3D11_VIDEO_USAGE_PLAYBACK_NORMAL;
        HR(vd->CreateVideoProcessorEnumerator(&content,&list));
        HR(vd->CreateVideoProcessor(list.Get(),0,&processor));
        D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC view{};
        view.ViewDimension=D3D11_VPOV_DIMENSION_TEXTURE2D;
        HR(vd->CreateVideoProcessorOutputView(rgba.Get(),list.Get(),&view,&output));
        D3D11_VIDEO_PROCESSOR_COLOR_SPACE color{};
        color.YCbCr_Matrix=1;
        color.Nominal_Range=D3D11_VIDEO_PROCESSOR_NOMINAL_RANGE_16_235;
        video->VideoProcessorSetStreamColorSpace(processor.Get(),0,&color);
        color.Nominal_Range=D3D11_VIDEO_PROCESSOR_NOMINAL_RANGE_0_255;
        video->VideoProcessorSetOutputColorSpace(processor.Get(),&color);
        video->VideoProcessorSetStreamAutoProcessingMode(processor.Get(),0,FALSE);
        RECT rect={0,0,(LONG)d.Width,(LONG)d.Height};
        video->VideoProcessorSetStreamSourceRect(processor.Get(),0,TRUE,&rect);
        video->VideoProcessorSetStreamDestRect(processor.Get(),0,TRUE,&rect);
        HR(dev->CreateTexture2D(&d,nullptr,&shared));
        object=registerObject(device,shared.Get(),name,GL_TEXTURE_2D,0 /* WGL_ACCESS_READ_ONLY_NV */);
        REQUIRE(object);
    }
    void draw(const VideoSurface& src) {
        D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC view{};
        view.ViewDimension=D3D11_VPIV_DIMENSION_TEXTURE2D;
        ComPtr<ID3D11VideoProcessorInputView> input;
        HR(vd->CreateVideoProcessorInputView(src.texture.Get(),list.Get(),&view,&input));
        D3D11_VIDEO_PROCESSOR_STREAM stream{};
        stream.Enable=TRUE;stream.pInputSurface=input.Get();
        HR(video->VideoProcessorBlt(processor.Get(),output.Get(),0,1,&stream));
        ctx->CopyResource(shared.Get(),rgba.Get());
    }
};

extern "C" int yl_gl_begin(SharedOutput** state,VideoSurface* src,unsigned name,unsigned, int changed) {
    try {
        if(*state && (*state)->dev.Get()!=src->reader->dev.Get()) {
            delete *state;*state=nullptr;
        }
        if(!*state) {
            auto created=std::make_unique<SharedOutput>();
            created->initOutput(*src,name);
            *state=created.release();
            changed=1;
        }
        auto& target=**state;
        if(changed) target.draw(*src);
        if(!target.lock(target.device,1,&target.object)) return 0;
        return 1;
    } catch(...) {return 0;}
}
extern "C" void yl_gl_end(SharedOutput* state) {state->unlock(state->device,1,&state->object);}
extern "C" void yl_gl_close(SharedOutput* state) {delete state;}
