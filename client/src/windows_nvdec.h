// NVIDIA Video Codec SDK 12.2. No CUDA toolkit or linked driver requirement.
// All CUVID callbacks are synchronous on the dedicated decoder worker.
#include "../vendor/nv-codec-headers/dynlink_cuda.h"
#define TIMECODE YL_CUVID_TIMECODE
#include "../vendor/nv-codec-headers/dynlink_nvcuvid.h"
#undef TIMECODE

struct NvDecoder {
    static FARPROC symbol(bool video,const char* name) {
        static HMODULE cuda=LoadLibraryExW(L"nvcuda.dll",nullptr,LOAD_LIBRARY_SEARCH_SYSTEM32);
        static HMODULE nv=LoadLibraryExW(L"nvcuvid.dll",nullptr,LOAD_LIBRARY_SEARCH_SYSTEM32);
        auto lib=video?nv:cuda;
        auto fn=lib?GetProcAddress(lib,name):nullptr;
        if(!fn) throw E_NOINTERFACE;
        return fn;
    }
#define YL_CUDA(name) t##name* name=reinterpret_cast<t##name*>(symbol(false,#name))
#define YL_CUVID(name) t##name* name=reinterpret_cast<t##name*>(symbol(true,#name))
    YL_CUDA(cuInit);
    YL_CUDA(cuDeviceGet);
    YL_CUDA(cuCtxCreate_v2);
    YL_CUDA(cuCtxDestroy_v2);
    YL_CUDA(cuMemcpy2D_v2);
    YL_CUVID(cuvidGetDecoderCaps);
    YL_CUVID(cuvidCreateDecoder);
    YL_CUVID(cuvidDestroyDecoder);
    YL_CUVID(cuvidCreateVideoParser);
    YL_CUVID(cuvidDestroyVideoParser);
    YL_CUVID(cuvidParseVideoData);
    YL_CUVID(cuvidDecodePicture);
    YL_CUVID(cuvidMapVideoFrame64);
    YL_CUVID(cuvidUnmapVideoFrame64);
#undef YL_CUDA
#undef YL_CUVID
    CUcontext context=nullptr;
    CUvideodecoder decoder=nullptr;
    CUvideoparser parser=nullptr;
    cudaVideoCodec codec{};
    unsigned w=0,h=0,codedW=0,codedH=0;
    uint8_t *target=nullptr;
    int result=0;
    ~NvDecoder(){
        if(parser) cuvidDestroyVideoParser(parser);
        if(decoder) cuvidDestroyDecoder(decoder);
        if(context) cuCtxDestroy_v2(context);
    }
    void open(unsigned width,unsigned height,unsigned format) {
        w=width;h=height;
        CUdevice gpu{};
        REQUIRE(!cuInit(0) && !cuDeviceGet(&gpu,0) && !cuCtxCreate_v2(&context,0,gpu));
        codec=format==1?cudaVideoCodec_HEVC:cudaVideoCodec_AV1;
        CUVIDDECODECAPS caps{};
        caps.eCodecType=codec;
        caps.eChromaFormat=cudaVideoChromaFormat_420;
        REQUIRE(!cuvidGetDecoderCaps(&caps) && caps.bIsSupported && (caps.nOutputFormatMask&1)
            && w<=caps.nMaxWidth && h<=caps.nMaxHeight);
        CUVIDPARSERPARAMS p{};
        p.CodecType=codec;
        p.ulMaxNumDecodeSurfaces=1;
        p.ulMaxDisplayDelay=0;
        p.pUserData=this;
        p.pfnSequenceCallback=sequence;
        p.pfnDecodePicture=picture;
        p.pfnDisplayPicture=display;
        REQUIRE(!cuvidCreateVideoParser(&parser,&p));
    }
    static int CUDAAPI sequence(void* user,CUVIDEOFORMAT* fmt) {
        auto& s=*static_cast<NvDecoder*>(user);
        if(fmt->codec!=s.codec || fmt->bit_depth_luma_minus8 || fmt->bit_depth_chroma_minus8 ||
           fmt->chroma_format!=cudaVideoChromaFormat_420 || !fmt->progressive_sequence ||
           fmt->coded_width<s.w || fmt->coded_width>s.w+128 || fmt->coded_height<s.h || fmt->coded_height>s.h+128 ||
           fmt->display_area.left || fmt->display_area.top || fmt->display_area.right!=s.w ||
           fmt->display_area.bottom!=s.h || fmt->min_num_decode_surfaces>24) return 0;
        if(s.decoder) return s.codedW==fmt->coded_width && s.codedH==fmt->coded_height;
        CUVIDDECODECREATEINFO c{};
        c.CodecType=s.codec;
        c.ChromaFormat=fmt->chroma_format;
        c.ulWidth=s.codedW=fmt->coded_width;
        c.ulHeight=s.codedH=fmt->coded_height;
        c.ulTargetWidth=s.w;c.ulTargetHeight=s.h;
        c.display_area.right=(short)s.w;c.display_area.bottom=(short)s.h;
        c.ulNumDecodeSurfaces=std::max<unsigned>(fmt->min_num_decode_surfaces,2);
        c.ulNumOutputSurfaces=2;
        c.OutputFormat=cudaVideoSurfaceFormat_NV12;
        c.DeinterlaceMode=cudaVideoDeinterlaceMode_Weave;
        c.ulCreationFlags=cudaVideoCreate_PreferCUVID;
        return s.cuvidCreateDecoder(&s.decoder,&c)==CUDA_SUCCESS?(int)c.ulNumDecodeSurfaces:0;
    }
    static int CUDAAPI picture(void* user,CUVIDPICPARAMS* pic){
        auto& s=*static_cast<NvDecoder*>(user);
        return s.decoder && !s.cuvidDecodePicture(s.decoder,pic);
    }
    static int CUDAAPI display(void* user,CUVIDPARSERDISPINFO* frame){
        auto& s=*static_cast<NvDecoder*>(user);
        if(!frame || !s.target || !s.decoder) return 0;
        CUVIDPROCPARAMS params{};
        params.progressive_frame=1;
        unsigned long long ptr=0;
        unsigned pitch=0;
        if(s.cuvidMapVideoFrame64(s.decoder,frame->picture_index,&ptr,&pitch,&params)) return 0;
        CUDA_MEMCPY2D copy{};
        copy.srcMemoryType=CU_MEMORYTYPE_DEVICE; copy.srcDevice=ptr; copy.srcPitch=pitch;
        copy.dstMemoryType=CU_MEMORYTYPE_HOST; copy.dstHost=s.target; copy.dstPitch=s.w;
        copy.WidthInBytes=s.w; copy.Height=s.h*3/2;
        bool ok=pitch>=s.w && !s.cuMemcpy2D_v2(&copy);
        s.cuvidUnmapVideoFrame64(s.decoder,ptr);
        s.result=ok?1:-1;
        return ok;
    }
    int decode(const uint8_t* bytes,unsigned len,uint8_t* out) {
        if(!out)return -1;
        result=0;target=out;
        CUVIDSOURCEDATAPACKET packet{};
        packet.flags=CUVID_PKT_ENDOFPICTURE;
        packet.payload=bytes;packet.payload_size=len;
        auto err=cuvidParseVideoData(parser,&packet);
        target=nullptr;
        return err?-1:result;
    }
};
