// Media Foundation objects live and die on their capture/decoder worker.
// DXGI -> D3D11 video processor -> NVENC. No readback on the sender.
#define NOMINMAX
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <wrl/client.h>
#include <d3d11.h>
#include <dxgi1_2.h>
#include <mfapi.h>
#include <mfidl.h>
#include <mferror.h>
#include <codecapi.h>
#include <wmcodecdsp.h>
#include <algorithm>
#include <chrono>
#include <cstdio>
#include <vector>
#include <memory>
#include <mutex>
#include <GL/gl.h>
#include <d3d10.h>
#include "../vendor/nv-codec-headers/nvEncodeAPI.h"
using Microsoft::WRL::ComPtr;
using Clock = std::chrono::steady_clock;
static unsigned micros(Clock::time_point start) {
    return (unsigned)std::chrono::duration_cast<std::chrono::microseconds>(Clock::now()-start).count();
}
static void failed(int line, long code) {
    fprintf(stderr,"[video] Windows backend line %d: 0x%08lx\n",line,code);
    throw line;
}
#define HR(expr) do { HRESULT hr_=(expr); if(FAILED(hr_)) failed(__LINE__,hr_); } while(0)
#define NV(expr) do { NVENCSTATUS nv_=(expr); if(nv_!=NV_ENC_SUCCESS) failed(__LINE__,nv_); } while(0)
#define REQUIRE(expr) do { if(!(expr)) failed(__LINE__,E_FAIL); } while(0)

#include "windows_nvdec.h"

// Same wire IDs as native/codec.rs. Only 8-bit 4:2:0 video is negotiated.
static GUID subtype(unsigned codec) {
    return codec==2 ? MFVideoFormat_AV1 : codec==1 ? MFVideoFormat_HEVC : MFVideoFormat_H264;
}
struct Device {
    ComPtr<ID3D11Device> dev;
    ComPtr<ID3D11DeviceContext> ctx;
    void init(IDXGIAdapter* adapter) {
        HR(D3D11CreateDevice(adapter,adapter?D3D_DRIVER_TYPE_UNKNOWN:D3D_DRIVER_TYPE_HARDWARE,
            nullptr,D3D11_CREATE_DEVICE_VIDEO_SUPPORT|D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            nullptr,0,D3D11_SDK_VERSION,&dev,nullptr,&ctx));
        ComPtr<ID3D10Multithread> mt;
        HR(ctx.As(&mt));
        mt->SetMultithreadProtected(TRUE);
    }
};
struct Runtime {
    // Some Windows Server installations omit Media Foundation. Resolve its
    // APIs only when opening a codec so startup and the fallback paths work.
    static FARPROC resolve(const char* name) {
        static HMODULE const lib=LoadLibraryExW(L"mfplat.dll",nullptr,LOAD_LIBRARY_SEARCH_SYSTEM32);
        return lib ? GetProcAddress(lib,name) : nullptr;
    }
#define YL_MF_API(name) decltype(&::name) name=reinterpret_cast<decltype(&::name)>(resolve(#name))
    YL_MF_API(MFStartup);
    YL_MF_API(MFShutdown);
    YL_MF_API(MFCreateMediaType);
    YL_MF_API(MFCreateSample);
    YL_MF_API(MFCreateMemoryBuffer);
    YL_MF_API(MFCreateAlignedMemoryBuffer);
    YL_MF_API(MFCreateDXGIDeviceManager);
    YL_MF_API(MFCreateDXGISurfaceBuffer);
    YL_MF_API(MFTEnumEx);
#undef YL_MF_API
    bool com=false,mf=false;
    void startMedia() {
        REQUIRE(MFStartup && MFShutdown && MFCreateMediaType && MFCreateSample &&
                MFCreateMemoryBuffer && MFCreateAlignedMemoryBuffer &&
                MFCreateDXGIDeviceManager && MFCreateDXGISurfaceBuffer && MFTEnumEx);
        HR(MFStartup(MF_VERSION,MFSTARTUP_LITE));mf=true;
    }
    ~Runtime(){if(mf) MFShutdown();if(com) CoUninitialize();}
};
// AMD and Intel drivers can expose an asynchronous hardware H.264
// transform through Windows Media Foundation. Only use DXGI-aware hardware.
struct HardwareMft : Runtime {
    ComPtr<IMFDXGIDeviceManager> manager;
    ComPtr<IMFActivate> active;
    ComPtr<IMFTransform> transform;
    ComPtr<IMFMediaEventGenerator> events;
    unsigned fps=0,credits=0;
    ~HardwareMft(){
        if(active) active->ShutdownObject();
    }
    void open(ID3D11Device* device,UINT w,UINT h,UINT rate,UINT bitrate,unsigned codec){
        fps=rate;
        HRESULT status=CoInitializeEx(nullptr,COINIT_MULTITHREADED);
        com=SUCCEEDED(status);if(status!=RPC_E_CHANGED_MODE) HR(status);
        startMedia();
        UINT token;
        HR(MFCreateDXGIDeviceManager(&token,&manager));
        HR(manager->ResetDevice(device,token));
        MFT_REGISTER_TYPE_INFO in{MFMediaType_Video,MFVideoFormat_NV12};
        MFT_REGISTER_TYPE_INFO out{MFMediaType_Video,subtype(codec)};
        IMFActivate** list=nullptr;
        UINT32 count=0;
        HR(MFTEnumEx(MFT_CATEGORY_VIDEO_ENCODER,MFT_ENUM_FLAG_HARDWARE|MFT_ENUM_FLAG_SORTANDFILTER,
                     &in,&out,&list,&count));
        for(UINT32 i=0;i<count;i++) {
            if(!active) {
                ComPtr<IMFTransform> candidate;
                ComPtr<IMFAttributes> attrs;
                UINT32 aware=0;
                if(SUCCEEDED(list[i]->ActivateObject(IID_PPV_ARGS(&candidate))) &&
                   SUCCEEDED(candidate->GetAttributes(&attrs)) &&
                   SUCCEEDED(attrs->SetUINT32(MF_TRANSFORM_ASYNC_UNLOCK,TRUE)) &&
                   SUCCEEDED(attrs->GetUINT32(MF_SA_D3D11_AWARE,&aware)) && aware &&
                   SUCCEEDED(candidate->ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER,(ULONG_PTR)manager.Get()))){
                    active=list[i];transform=candidate;
                    attrs->SetUINT32(MF_LOW_LATENCY,TRUE);
                } else if(candidate) list[i]->ShutdownObject();
            }
            list[i]->Release();
        }
        CoTaskMemFree(list);
        REQUIRE(transform);
        HR(transform.As(&events));
        ComPtr<ICodecAPI> config;
        if(SUCCEEDED(transform.As(&config))){
            VARIANT v{};v.vt=VT_UI4;v.ulVal=0;
            config->SetValue(&CODECAPI_AVEncMPVDefaultBPictureCount,&v);
            v.ulVal=rate;config->SetValue(&CODECAPI_AVEncMPVGOPSize,&v);
            v.vt=VT_BOOL;v.boolVal=VARIANT_TRUE;config->SetValue(&CODECAPI_AVLowLatencyMode,&v);
        }
        for(bool output : {true,false}){
            ComPtr<IMFMediaType> t;
            HR(MFCreateMediaType(&t));
            HR(t->SetGUID(MF_MT_MAJOR_TYPE,MFMediaType_Video));
            HR(t->SetGUID(MF_MT_SUBTYPE,output?subtype(codec):MFVideoFormat_NV12));
            HR(t->SetUINT32(MF_MT_INTERLACE_MODE,MFVideoInterlace_Progressive));
            HR(MFSetAttributeSize(t.Get(),MF_MT_FRAME_SIZE,w,h));
            HR(MFSetAttributeRatio(t.Get(),MF_MT_FRAME_RATE,rate,1));
            HR(MFSetAttributeRatio(t.Get(),MF_MT_PIXEL_ASPECT_RATIO,1,1));
            if(output){
                HR(t->SetUINT32(MF_MT_AVG_BITRATE,bitrate));
                if(!codec) HR(t->SetUINT32(MF_MT_MPEG2_PROFILE,eAVEncH264VProfile_High));
                HR(transform->SetOutputType(0,t.Get(),0));
            }else{
                HR(transform->SetInputType(0,t.Get(),0));
            }
        }
        HR(transform->ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,0));
        HR(transform->ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM,0));
    }
    bool encode(Device& gpu,ID3D11Texture2D* src,uint64_t seq,std::vector<uint8_t>& packet) {
        // Poll async credits with a deadline. Some drivers require several
        // input frames before producing the first access unit.
        const auto start=Clock::now();
        bool sent=false;
        while(micros(start)<400000){
            if(credits && !sent){
                ComPtr<ID3D11Texture2D> dst;
                D3D11_TEXTURE2D_DESC desc{};
                src->GetDesc(&desc);
                HR(gpu.dev->CreateTexture2D(&desc,nullptr,&dst));
                gpu.ctx->CopyResource(dst.Get(),src);
                ComPtr<IMFMediaBuffer> buffer;
                HR(MFCreateDXGISurfaceBuffer(__uuidof(ID3D11Texture2D),dst.Get(),0,FALSE,&buffer));
                DWORD capacity=0;HR(buffer->GetMaxLength(&capacity));HR(buffer->SetCurrentLength(capacity));
                ComPtr<IMFSample> sample;
                HR(MFCreateSample(&sample)); HR(sample->AddBuffer(buffer.Get()));
                HR(sample->SetSampleTime(10000000ll*seq/fps));
                HR(sample->SetSampleDuration(10000000ll/fps));
                HR(transform->ProcessInput(0,sample.Get(),0));
                --credits;sent=true;
            }
            ComPtr<IMFMediaEvent> event;
            HRESULT hr=events->GetEvent(MF_EVENT_FLAG_NO_WAIT,&event);
            if(hr==MF_E_NO_EVENTS_AVAILABLE){
                if(sent && credits && micros(start)>4000) return false;
                Sleep(1);continue;
            }
            HR(hr);
            MediaEventType type;
            HR(event->GetType(&type));
            HRESULT status;HR(event->GetStatus(&status));HR(status);
            if(type==METransformNeedInput) {++credits;continue;}
            if(type!=METransformHaveOutput) continue;
            MFT_OUTPUT_STREAM_INFO info{};
            HR(transform->GetOutputStreamInfo(0,&info));
            ComPtr<IMFSample> sample;
            if(!(info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES)){
                ComPtr<IMFMediaBuffer> buffer;
                HR(MFCreateSample(&sample));HR(MFCreateMemoryBuffer(info.cbSize,&buffer));
                HR(sample->AddBuffer(buffer.Get()));
            }
            MFT_OUTPUT_DATA_BUFFER data{};
            data.pSample=sample.Get();
            DWORD flags;
            hr=transform->ProcessOutput(0,1,&data,&flags);
            if(data.pEvents) data.pEvents->Release();
            if(!sample)sample.Attach(data.pSample);
            HR(hr); REQUIRE(sample);
            ComPtr<IMFMediaBuffer> encoded;
            HR(sample->ConvertToContiguousBuffer(&encoded));
            BYTE* p; DWORD n;
            HR(encoded->Lock(&p,nullptr,&n));
            packet.assign(p,p+n);
            HR(encoded->Unlock());
            return true;
        }
        failed(__LINE__,MF_E_NO_EVENTS_AVAILABLE);
        return false;
    }
};

struct Encoder : Device {
    std::unique_ptr<HardwareMft> hardware;
    ComPtr<IDXGIOutputDuplication> duplication;
    ComPtr<ID3D11Texture2D> desktop, nv12;
    ComPtr<ID3D11VideoContext> video;
    ComPtr<ID3D11VideoProcessor> processor;
    ComPtr<ID3D11VideoProcessorInputView> input;
    ComPtr<ID3D11VideoProcessorOutputView> output;
    unsigned w=0,h=0,fps=0;
    uint64_t seq=0;
    Clock::time_point last;
    HMODULE dll=nullptr;
    NV_ENCODE_API_FUNCTION_LIST api{};
    void* enc=nullptr;
    NV_ENC_REGISTERED_PTR reg=nullptr;
    NV_ENC_OUTPUT_PTR bits=nullptr;
    NV_ENC_CONFIG activeConfig{};
    NV_ENC_INITIALIZE_PARAMS activeParams{};
    std::vector<uint8_t> packet;
    ~Encoder() {
        if(enc) {
            if(bits) api.nvEncDestroyBitstreamBuffer(enc,bits);
            if(reg) api.nvEncUnregisterResource(enc,reg);
            api.nvEncDestroyEncoder(enc);
        }
        if(dll) FreeLibrary(dll);
    }
    void open(unsigned id,unsigned maxWidth,unsigned rate,unsigned quality,unsigned codec,unsigned* info) {
        fps=rate;
        ComPtr<IDXGIFactory1> factory;
        HR(CreateDXGIFactory1(IID_PPV_ARGS(&factory)));
        DXGI_OUTPUT_DESC desc{};
        for(UINT i=0;!duplication;++i) {
            ComPtr<IDXGIAdapter1> adapter;
            HR(factory->EnumAdapters1(i,&adapter));
            for(UINT j=0;;++j) {
                ComPtr<IDXGIOutput> out;
                if(FAILED(adapter->EnumOutputs(j,&out))) break;
                if(FAILED(out->GetDesc(&desc)) || !desc.AttachedToDesktop ||
                    (unsigned)(uintptr_t)desc.Monitor!=id) continue;
                REQUIRE(desc.Rotation==DXGI_MODE_ROTATION_IDENTITY);
                init(adapter.Get());
                ComPtr<IDXGIOutput1> out1;
                HR(out.As(&out1));
                HR(out1->DuplicateOutput(dev.Get(),&duplication));
                break;
            }
        }
        DXGI_OUTDUPL_DESC dup{};
        duplication->GetDesc(&dup);
        const UINT sw=dup.ModeDesc.Width, sh=dup.ModeDesc.Height;
        REQUIRE(sw && sh);
        w=std::min(sw,maxWidth)&~1u;
        h=(UINT)((uint64_t)w*sh/sw)&~1u;
        REQUIRE(w>=64 && h>=64 && h<=8192 && (uint64_t)w*h<=12000000);
        D3D11_TEXTURE2D_DESC tex{};
        tex.Width=sw;tex.Height=sh;tex.Format=DXGI_FORMAT_B8G8R8A8_UNORM;
        tex.ArraySize=tex.MipLevels=tex.SampleDesc.Count=1;
        tex.BindFlags=D3D11_BIND_RENDER_TARGET;
        HR(dev->CreateTexture2D(&tex,nullptr,&desktop));
        tex.Width=w;tex.Height=h;tex.Format=DXGI_FORMAT_NV12;
        HR(dev->CreateTexture2D(&tex,nullptr,&nv12));
        ComPtr<ID3D11VideoDevice> vd;
        HR(dev.As(&vd)); HR(ctx.As(&video));
        D3D11_VIDEO_PROCESSOR_CONTENT_DESC content{};
        content.InputFrameFormat=D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE;
        content.InputFrameRate=content.OutputFrameRate={fps,1};
        content.InputWidth=sw;content.InputHeight=sh;
        content.OutputWidth=w;content.OutputHeight=h;
        content.Usage=D3D11_VIDEO_USAGE_PLAYBACK_NORMAL;
        ComPtr<ID3D11VideoProcessorEnumerator> list;
        HR(vd->CreateVideoProcessorEnumerator(&content,&list));
        HR(vd->CreateVideoProcessor(list.Get(),0,&processor));
        D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC in{};
        in.ViewDimension=D3D11_VPIV_DIMENSION_TEXTURE2D;
        HR(vd->CreateVideoProcessorInputView(desktop.Get(),list.Get(),&in,&input));
        D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC out{};
        out.ViewDimension=D3D11_VPOV_DIMENSION_TEXTURE2D;
        HR(vd->CreateVideoProcessorOutputView(nv12.Get(),list.Get(),&out,&output));
        D3D11_VIDEO_PROCESSOR_COLOR_SPACE cs{};
        cs.YCbCr_Matrix=1; cs.Nominal_Range=D3D11_VIDEO_PROCESSOR_NOMINAL_RANGE_16_235;
        video->VideoProcessorSetOutputColorSpace(processor.Get(),&cs);
        video->VideoProcessorSetStreamAutoProcessingMode(processor.Get(),0,FALSE);
        video->VideoProcessorSetStreamFrameFormat(processor.Get(),0,D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
        const UINT bitrate=(UINT)std::clamp<uint64_t>((uint64_t)w*h*fps*quality/500,1000000,80000000);
        if(!GetEnvironmentVariableW(L"YUANLIAN_FORCE_MFT",nullptr,0)) {
            try {
                openNvenc(bitrate,codec);
                info[0]=w;info[1]=h;info[2]=1;
                return;
            } catch(...) { /* try a Windows hardware transform */ }
        }
        hardware=std::make_unique<HardwareMft>();
        hardware->open(dev.Get(),w,h,fps,bitrate,codec);
        info[0]=w;info[1]=h;info[2]=3;
    }
    void openNvenc(UINT bitrate,unsigned format) {
        dll=LoadLibraryExW(L"nvEncodeAPI64.dll",nullptr,LOAD_LIBRARY_SEARCH_SYSTEM32);
        REQUIRE(dll);
        auto create=reinterpret_cast<decltype(&NvEncodeAPICreateInstance)>(GetProcAddress(dll,"NvEncodeAPICreateInstance"));
        REQUIRE(create);
        api.version=NV_ENCODE_API_FUNCTION_LIST_VER;
        NV(create(&api));
        NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS session{};
        session.version=NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS_VER;
        session.apiVersion=NVENCAPI_VERSION;
        session.device=dev.Get();session.deviceType=NV_ENC_DEVICE_TYPE_DIRECTX;
        NV(api.nvEncOpenEncodeSessionEx(&session,&enc));
        NV_ENC_PRESET_CONFIG preset{};
        preset.version=NV_ENC_PRESET_CONFIG_VER;
        preset.presetCfg.version=NV_ENC_CONFIG_VER;
        const auto codec=format==2?NV_ENC_CODEC_AV1_GUID:format==1?NV_ENC_CODEC_HEVC_GUID:NV_ENC_CODEC_H264_GUID;
        const auto speed=NV_ENC_PRESET_P2_GUID;
        const auto tuning=NV_ENC_TUNING_INFO_ULTRA_LOW_LATENCY;
        NV(api.nvEncGetEncodePresetConfigEx(enc,codec,speed,tuning,&preset));
        auto& cfg=preset.presetCfg;
        cfg.profileGUID=format==2?NV_ENC_AV1_PROFILE_MAIN_GUID:format==1?NV_ENC_HEVC_PROFILE_MAIN_GUID:NV_ENC_H264_PROFILE_HIGH_GUID;
        cfg.gopLength=fps;cfg.frameIntervalP=1;
        cfg.rcParams.rateControlMode=NV_ENC_PARAMS_RC_CBR;
        cfg.rcParams.averageBitRate=cfg.rcParams.maxBitRate=bitrate;
        cfg.rcParams.enableLookahead=0;cfg.rcParams.zeroReorderDelay=1;
        cfg.rcParams.vbvBufferSize=bitrate*2/fps;
        cfg.rcParams.vbvInitialDelay=bitrate/fps;
        if(format==2){
            auto& av1=cfg.encodeCodecConfig.av1Config;
            av1.idrPeriod=fps; av1.repeatSeqHdr=1; av1.outputAnnexBFormat=0;
            av1.colorPrimaries=NV_ENC_VUI_COLOR_PRIMARIES_BT709;
            av1.transferCharacteristics=NV_ENC_VUI_TRANSFER_CHARACTERISTIC_BT709;
            av1.matrixCoefficients=NV_ENC_VUI_MATRIX_COEFFS_BT709;
        }else{
            auto& h=cfg.encodeCodecConfig;
            if(format==1){
                h.hevcConfig.repeatSPSPPS=1; h.hevcConfig.idrPeriod=fps;
            }else{
                h.h264Config.repeatSPSPPS=1; h.h264Config.idrPeriod=fps;
            }
            auto& vui=format==1?h.hevcConfig.hevcVUIParameters:h.h264Config.h264VUIParameters;
            vui.videoSignalTypePresentFlag=vui.colourDescriptionPresentFlag=1;
            vui.colourPrimaries=NV_ENC_VUI_COLOR_PRIMARIES_BT709;
            vui.transferCharacteristics=NV_ENC_VUI_TRANSFER_CHARACTERISTIC_BT709;
            vui.colourMatrix=NV_ENC_VUI_MATRIX_COEFFS_BT709;
        }
        NV_ENC_INITIALIZE_PARAMS p{};
        p.version=NV_ENC_INITIALIZE_PARAMS_VER;
        p.encodeGUID=codec;p.presetGUID=speed;p.tuningInfo=tuning;
        p.encodeWidth=p.darWidth=w;p.encodeHeight=p.darHeight=h;
        p.frameRateNum=fps;p.frameRateDen=1;p.enablePTD=1;p.encodeConfig=&cfg;
        NV(api.nvEncInitializeEncoder(enc,&p));
        activeConfig=cfg;
        activeParams=p;
        activeParams.encodeConfig=&activeConfig;
        NV_ENC_REGISTER_RESOURCE r{};
        r.version=NV_ENC_REGISTER_RESOURCE_VER;r.width=w;r.height=h;
        r.resourceType=NV_ENC_INPUT_RESOURCE_TYPE_DIRECTX;
        r.resourceToRegister=nv12.Get();r.bufferFormat=NV_ENC_BUFFER_FORMAT_NV12;
        NV(api.nvEncRegisterResource(enc,&r));reg=r.registeredResource;
        NV_ENC_CREATE_BITSTREAM_BUFFER b{};
        b.version=NV_ENC_CREATE_BITSTREAM_BUFFER_VER;
        NV(api.nvEncCreateBitstreamBuffer(enc,&b));bits=b.bitstreamBuffer;
    }
    bool setRate(unsigned bps) {
        if(hardware) {
            ComPtr<ICodecAPI> config;
            if(FAILED(hardware->transform.As(&config))) return false;
            VARIANT v{};v.vt=VT_UI4;v.ulVal=bps;
            return SUCCEEDED(config->SetValue(&CODECAPI_AVEncCommonMeanBitRate,&v));
        }
        if(!enc || !api.nvEncReconfigureEncoder) return false;
        auto updated=activeConfig;
        updated.rcParams.averageBitRate=updated.rcParams.maxBitRate=bps;
        NV_ENC_RECONFIGURE_PARAMS change{};
        change.version=NV_ENC_RECONFIGURE_PARAMS_VER;
        change.reInitEncodeParams=activeParams;
        change.reInitEncodeParams.encodeConfig=&updated;
        if(api.nvEncReconfigureEncoder(enc,&change)!=NV_ENC_SUCCESS) return false;
        activeConfig=updated;
        return true;
    }
    int next(const uint8_t** data,unsigned* times) {
        auto start=Clock::now();
        DXGI_OUTDUPL_FRAME_INFO frame{};
        ComPtr<IDXGIResource> resource;
        HRESULT result=duplication->AcquireNextFrame(seq?0:80,&frame,&resource);
        if(result==DXGI_ERROR_WAIT_TIMEOUT) {
            if(!seq || micros(last)<400000) return 0;
        } else {
            HR(result);
            ComPtr<ID3D11Texture2D> texture;
            HR(resource.As(&texture));
            ctx->CopyResource(desktop.Get(),texture.Get());
            HR(duplication->ReleaseFrame());
            D3D11_VIDEO_PROCESSOR_STREAM stream{};
            stream.Enable=TRUE;stream.pInputSurface=input.Get();
            HR(video->VideoProcessorBlt(processor.Get(),output.Get(),0,1,&stream));
        }
        times[0]=micros(start);start=Clock::now();
        if(hardware) {
            if(!hardware->encode(*this,nv12.Get(),seq++,packet)) return 0;
            times[1]=micros(start);last=Clock::now();
            *data=packet.data();
            return (int)packet.size();
        }
        NV_ENC_MAP_INPUT_RESOURCE m{};
        m.version=NV_ENC_MAP_INPUT_RESOURCE_VER;m.registeredResource=reg;
        NV(api.nvEncMapInputResource(enc,&m));
        NV_ENC_PIC_PARAMS p{};
        p.version=NV_ENC_PIC_PARAMS_VER;p.inputWidth=w;p.inputHeight=h;
        p.inputBuffer=m.mappedResource;p.outputBitstream=bits;
        p.bufferFmt=m.mappedBufferFmt;p.pictureStruct=NV_ENC_PIC_STRUCT_FRAME;
        p.inputTimeStamp=seq++;
        NVENCSTATUS status=api.nvEncEncodePicture(enc,&p);
        if(status!=NV_ENC_SUCCESS){api.nvEncUnmapInputResource(enc,m.mappedResource);NV(status);}
        NV_ENC_LOCK_BITSTREAM lock{};
        lock.version=NV_ENC_LOCK_BITSTREAM_VER;lock.outputBitstream=bits;
        NV(api.nvEncLockBitstream(enc,&lock));
        auto ptr=static_cast<uint8_t*>(lock.bitstreamBufferPtr);
        packet.assign(ptr,ptr+lock.bitstreamSizeInBytes);
        NV(api.nvEncUnlockBitstream(enc,bits));
        NV(api.nvEncUnmapInputResource(enc,m.mappedResource));
        times[1]=micros(start);last=Clock::now();
        *data=packet.data();
        return (int)packet.size();
    }
};

extern "C" void* yl_encoder_open(unsigned id,unsigned width,unsigned fps,unsigned quality,unsigned codec,unsigned* info) {
    try {auto p=std::make_unique<Encoder>();p->open(id,width,fps,quality,codec,info);return p.release();}
    catch(...){return nullptr;}
}
extern "C" int yl_encoder_next(void* e,const uint8_t** data,unsigned* times) {
    try {return static_cast<Encoder*>(e)->next(data,times);} catch(...){return -1;}
}
extern "C" void yl_encoder_close(void* e){delete static_cast<Encoder*>(e);}
extern "C" int yl_encoder_rate(void* e,unsigned bps) {
    try {return static_cast<Encoder*>(e)->setRate(bps);} catch(...){return 0;}
}

struct Readback : Device {
    std::mutex mutex;
    std::vector<ComPtr<ID3D11Texture2D>> freeTextures;
    ComPtr<ID3D11Texture2D> staging;
    UINT w=0,h=0;
    ComPtr<ID3D11Texture2D> acquire() {
        {
            std::lock_guard<std::mutex> held(mutex);
            if(!freeTextures.empty()) {
                auto tex=std::move(freeTextures.back());
                freeTextures.pop_back();
                return tex;
            }
        }
        D3D11_TEXTURE2D_DESC d{};
        d.Width=w;d.Height=h;
        d.Format=DXGI_FORMAT_NV12;
        d.MipLevels=d.ArraySize=d.SampleDesc.Count=1;
        ComPtr<ID3D11Texture2D> tex;
        HR(dev->CreateTexture2D(&d,nullptr,&tex));
        return tex;
    }
    void copy(ID3D11Texture2D* tex,UINT index,uint8_t* dest) {
        std::lock_guard<std::mutex> held(mutex);
        D3D11_TEXTURE2D_DESC d{};
        tex->GetDesc(&d);
        if(!staging) {
            d.Width=w;d.Height=h;d.ArraySize=d.MipLevels=1;
            d.Usage=D3D11_USAGE_STAGING;d.BindFlags=d.MiscFlags=0;
            d.CPUAccessFlags=D3D11_CPU_ACCESS_READ;
            HR(dev->CreateTexture2D(&d,nullptr,&staging));
        }
        D3D11_BOX rect{0,0,0,w,h,1};
        ctx->CopySubresourceRegion(staging.Get(),0,0,0,0,tex,index,&rect);
        D3D11_MAPPED_SUBRESOURCE data{};
        HR(ctx->Map(staging.Get(),0,D3D11_MAP_READ,0,&data));
        for(UINT y=0;y<h*3/2;y++)
            memcpy(dest+y*w,(uint8_t*)data.pData+y*data.RowPitch,w);
        ctx->Unmap(staging.Get(),0);
    }
};
struct VideoSurface {
    ComPtr<ID3D11Texture2D> texture;
    std::shared_ptr<Readback> reader;
    ~VideoSurface() {
        if(!texture) return;
        std::lock_guard<std::mutex> held(reader->mutex);
        if(reader->freeTextures.size()<3) reader->freeTextures.push_back(std::move(texture));
    }
};
#include "windows_gl.h"

struct Decoder : Runtime, Device {
    unsigned codec=0;
    std::unique_ptr<NvDecoder> nvidia;
    ComPtr<IMFActivate> activation;
    ~Decoder(){ if(activation) activation->ShutdownObject(); }
    void findTransform() {
        ComPtr<ID3D11VideoDevice> video;
        HR(dev.As(&video));
        const auto& profile=codec==1?D3D11_DECODER_PROFILE_HEVC_VLD_MAIN:D3D11_DECODER_PROFILE_AV1_VLD_PROFILE0;
        BOOL nv12=FALSE;
        HR(video->CheckVideoDecoderFormat(&profile,DXGI_FORMAT_NV12,&nv12));
        REQUIRE(nv12);
        MFT_REGISTER_TYPE_INFO in{MFMediaType_Video,subtype(codec)};
        IMFActivate** list=nullptr;
        UINT32 count=0;
        HR(MFTEnumEx(MFT_CATEGORY_VIDEO_DECODER,MFT_ENUM_FLAG_SYNCMFT|MFT_ENUM_FLAG_LOCALMFT|MFT_ENUM_FLAG_SORTANDFILTER,
                     &in,nullptr,&list,&count));
        for(UINT32 i=0;i<count;++i){
            if(!activation){
                ComPtr<IMFTransform> candidate;
                ComPtr<IMFAttributes> attrs;
                UINT32 aware=0;
                if(SUCCEEDED(list[i]->ActivateObject(IID_PPV_ARGS(&candidate))) &&
                   SUCCEEDED(candidate->GetAttributes(&attrs)) &&
                   SUCCEEDED(attrs->GetUINT32(MF_SA_D3D11_AWARE,&aware)) && aware){
                    activation=list[i];mft=candidate;
                }else if(candidate) list[i]->ShutdownObject();
            }
            list[i]->Release();
        }
        CoTaskMemFree(list);
        REQUIRE(mft);
    }
    ComPtr<IMFDXGIDeviceManager> manager;
    ComPtr<IMFTransform> mft;
    std::unique_ptr<VideoSurface> pending;
    std::shared_ptr<Readback> reader;
    unsigned w=0,h=0;
    bool software=false;
    unsigned stride=0,rows=0;
    MFT_OUTPUT_STREAM_INFO output{};
    LONGLONG timestamp=0;

    void set_output() {
        for(DWORD i=0;;i++) {
            ComPtr<IMFMediaType> t;
            HR(mft->GetOutputAvailableType(0,i,&t));
            GUID fmt;
            HR(t->GetGUID(MF_MT_SUBTYPE,&fmt));
            if(fmt==MFVideoFormat_NV12) {
                UINT32 width,height;
                HR(MFGetAttributeSize(t.Get(),MF_MT_FRAME_SIZE,&width,&height));
                REQUIRE(width>=w && height>=h && width<=w+32 && height<=h+32);
                HR(mft->SetOutputType(0,t.Get(),0));
                HR(mft->GetOutputStreamInfo(0,&output));
                stride=width;rows=height;
                t->GetUINT32(MF_MT_DEFAULT_STRIDE,&stride);
                REQUIRE(stride>=w && stride<=16384 && !(rows&1));
                return;
            }
        }
    }
    void open(unsigned width,unsigned height,bool cpu,unsigned format) {
        codec=format;
        if(codec){
            REQUIRE(!cpu && codec<=2);
            try {
                auto candidate=std::make_unique<NvDecoder>();
                candidate->open(width,height,codec);
                nvidia=std::move(candidate);return;
            } catch(...) { /* try D3D11 hardware decode via Media Foundation */ }
        }
        w=width;h=height;software=cpu;
        HRESULT c=CoInitializeEx(nullptr,COINIT_MULTITHREADED);
        com=SUCCEEDED(c);if(c!=RPC_E_CHANGED_MODE) HR(c);
        startMedia();
        if(!software) {
            init(nullptr);
            reader=std::make_shared<Readback>();
            reader->freeTextures.reserve(3);
            reader->dev=dev;reader->ctx=ctx;reader->w=w;reader->h=h;
            UINT token;
            HR(MFCreateDXGIDeviceManager(&token,&manager));
            HR(manager->ResetDevice(dev.Get(),token));
        }
        if(codec) findTransform();
        else HR(CoCreateInstance(CLSID_CMSH264DecoderMFT,nullptr,CLSCTX_INPROC_SERVER,IID_PPV_ARGS(&mft)));
        ComPtr<IMFAttributes> attrs;
        HR(mft->GetAttributes(&attrs));
        HR(attrs->SetUINT32(MF_LOW_LATENCY,TRUE));
        if(!software) HR(mft->ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER,reinterpret_cast<ULONG_PTR>(manager.Get())));
        ComPtr<IMFMediaType> input;
        HR(MFCreateMediaType(&input));
        HR(input->SetGUID(MF_MT_MAJOR_TYPE,MFMediaType_Video));
        HR(input->SetGUID(MF_MT_SUBTYPE,subtype(codec)));
        HR(input->SetUINT32(MF_MT_INTERLACE_MODE,MFVideoInterlace_Progressive));
        HR(MFSetAttributeSize(input.Get(),MF_MT_FRAME_SIZE,w,h));
        HR(MFSetAttributeRatio(input.Get(),MF_MT_FRAME_RATE,60,1));
        HR(mft->SetInputType(0,input.Get(),0));
        set_output();
        HR(mft->ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,0));
        HR(mft->ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM,0));
    }
    void copy(IMFSample* sample,uint8_t* dest) {
        ComPtr<IMFMediaBuffer> buffer;
        if(software) {
            HR(sample->ConvertToContiguousBuffer(&buffer));
            BYTE* src=nullptr;
            DWORD length=0;
            HR(buffer->Lock(&src,nullptr,&length));
            const bool fits=length>=stride*(rows+h/2);
            if(fits) {
                for(UINT y=0;y<h;y++) memcpy(dest+y*w,src+y*stride,w);
                for(UINT y=0;y<h/2;y++) memcpy(dest+(h+y)*w,src+(rows+y)*stride,w);
            }
            HR(buffer->Unlock());
            REQUIRE(fits);
            return;
        }
        HR(sample->GetBufferByIndex(0,&buffer));
        ComPtr<IMFDXGIBuffer> surface;
        HR(buffer.As(&surface));
        ComPtr<ID3D11Texture2D> tex;
        HR(surface->GetResource(IID_PPV_ARGS(&tex)));
        UINT index;
        HR(surface->GetSubresourceIndex(&index));
        D3D11_TEXTURE2D_DESC d{};
        tex->GetDesc(&d);
        REQUIRE(d.Format==DXGI_FORMAT_NV12 && d.Width>=w && d.Height>=h);
        if(dest) {
            reader->copy(tex.Get(),index,dest);
            return;
        }
        // A retained IMFSample can invoke the freed allocator after MFShutdown
        // when the window outlives the stream. Hand only D3D textures to the UI.
        pending=std::make_unique<VideoSurface>();
        pending->reader=reader;
        pending->texture=reader->acquire();
        D3D11_BOX rect{0,0,0,w,h,1};
        ctx->CopySubresourceRegion(pending->texture.Get(),0,0,0,0,tex.Get(),index,&rect);
    }
    int decode(const uint8_t* bytes,unsigned len,uint8_t* dest) {
        if(nvidia)return nvidia->decode(bytes,len,dest);
        ComPtr<IMFSample> sample;
        ComPtr<IMFMediaBuffer> input;
        // VideoToolbox may omit AUD. Give Media Foundation an explicit
        // access-unit boundary without modifying the software replay buffer.
        static const uint8_t aud[]={0,0,0,1,9,0xf0};
        bool hasAud=codec!=0, idr=codec && !timestamp;
        for(unsigned i=0;!codec && i+3<len;++i) {
            if(bytes[i] || bytes[i+1] || bytes[i+2]!=1) continue;
            const unsigned type=bytes[i+3]&31;
            if(type==9) hasAud=true;
            if(type>=1 && type<=5) {idr=type==5; break;}
        }
        const unsigned prefix=hasAud?0:sizeof(aud);
        HR(MFCreateMemoryBuffer(len+prefix,&input));
        BYTE* data=nullptr;
        HR(input->Lock(&data,nullptr,nullptr));
        if(prefix) memcpy(data,aud,prefix);
        memcpy(data+prefix,bytes,len); HR(input->Unlock());
        HR(input->SetCurrentLength(len+prefix));
        HR(MFCreateSample(&sample));HR(sample->AddBuffer(input.Get()));
        if(idr) HR(sample->SetUINT32(MFSampleExtension_CleanPoint,TRUE));
        if(!timestamp) HR(sample->SetUINT32(MFSampleExtension_Discontinuity,TRUE));
        HR(sample->SetSampleTime(timestamp));HR(sample->SetSampleDuration(166667));
        timestamp+=166667;
        HR(mft->ProcessInput(0,sample.Get(),0));
        int frames=0;
        for(int i=0;i<8;i++) {
            MFT_OUTPUT_DATA_BUFFER out{};
            ComPtr<IMFSample> frame;
            if(!(output.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES|MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES))) {
                REQUIRE(software && output.cbSize>0 && output.cbSize<=64*1024*1024);
                ComPtr<IMFMediaBuffer> memory;
                HR(MFCreateAlignedMemoryBuffer(output.cbSize,output.cbAlignment,&memory));
                HR(MFCreateSample(&frame));
                HR(frame->AddBuffer(memory.Get()));
                out.pSample=frame.Get();
            }
            DWORD status=0;
            HRESULT hr=mft->ProcessOutput(0,1,&out,&status);
            if(out.pEvents) out.pEvents->Release();
            if(!frame) frame.Attach(out.pSample);
            if(hr==MF_E_TRANSFORM_STREAM_CHANGE) { set_output();continue; }
            if(hr==MF_E_TRANSFORM_NEED_MORE_INPUT) return frames;
            HR(hr);
            REQUIRE(frame);
            copy(frame.Get(),dest);
            ++frames;
        }
        return -1;
    }
};
extern "C" void* yl_decoder_open(unsigned w,unsigned h,unsigned cpu,unsigned codec) {
    try {auto p=std::make_unique<Decoder>();p->open(w,h,cpu!=0,codec);return p.release();}
    catch(...){return nullptr;}
}
extern "C" unsigned yl_nvdec(void* d){return static_cast<Decoder*>(d)->nvidia?1:0;}
extern "C" unsigned yl_video_codecs(){
    unsigned mask=0;
    for(unsigned codec:{1u,2u}){
        try{ Decoder d;d.open(1920,1080,false,codec);mask|=codec; }catch(...){}
    }
    return mask;
}
extern "C" int yl_decode(void* d,const uint8_t* data,unsigned size,uint8_t* out) {
    try {return static_cast<Decoder*>(d)->decode(data,size,out);} catch(...){return -1;}
}
extern "C" void* yl_take_surface(void* d) {return static_cast<Decoder*>(d)->pending.release();}
extern "C" void yl_surface_release(void* f) { delete static_cast<VideoSurface*>(f); }
extern "C" int yl_surface_copy(void* f,uint8_t* dest) {
    auto s=static_cast<VideoSurface*>(f);
    try {s->reader->copy(s->texture.Get(),0,dest);return 1;} catch(...){return 0;}
}
extern "C" void yl_decoder_close(void* d){delete static_cast<Decoder*>(d);}
