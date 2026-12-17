#include <windows.h>
#include <mfapi.h>
#include <mfidl.h>
#include <mfreadwrite.h>
#include <wincodec.h>
#include <wrl/client.h>
using Microsoft::WRL::ComPtr;
#define CHECK(expr) do { HRESULT hr_=(expr); if(FAILED(hr_))return hr_; }while(false)
struct Apartment{
 HRESULT status=CoInitializeEx(nullptr,COINIT_MULTITHREADED);
 ~Apartment(){if(SUCCEEDED(status))CoUninitialize();}
};
struct Foundation{
 HRESULT status=MFStartup(MF_VERSION);
 ~Foundation(){if(SUCCEEDED(status))MFShutdown();}
};
extern "C" HRESULT mb_image(const wchar_t* path,void* data,unsigned char*(*alloc)(void*,UINT,UINT)){
 Apartment apt;
 ComPtr<IWICImagingFactory> f;
 CHECK(CoCreateInstance(CLSID_WICImagingFactory,nullptr,CLSCTX_INPROC_SERVER,IID_PPV_ARGS(&f)));
 ComPtr<IWICBitmapDecoder> dec;
 CHECK(f->CreateDecoderFromFilename(path,nullptr,GENERIC_READ,WICDecodeMetadataCacheOnDemand,&dec));
 ComPtr<IWICBitmapFrameDecode> frame;
 CHECK(dec->GetFrame(0,&frame));
 ComPtr<IWICBitmapSource> src;
 CHECK(WICConvertBitmapSource(GUID_WICPixelFormat32bppRGBA,frame.Get(),&src));
 UINT w=0,h=0;CHECK(src->GetSize(&w,&h));
 if(!w||!h||static_cast<UINT64>(w)*h>64000000)return E_INVALIDARG;
 BYTE* dest=alloc(data,w,h);if(!dest)return E_OUTOFMEMORY;
 return src->CopyPixels(nullptr,w*4,w*h*4,dest);
}
extern "C" HRESULT mb_audio(const wchar_t* path,void* data,int(*append)(void*,BYTE*,UINT),UINT* channels,UINT* rate){
 Apartment apt; Foundation mf; CHECK(mf.status);
 ComPtr<IMFSourceReader> reader;
 CHECK(MFCreateSourceReaderFromURL(path,nullptr,&reader));
 const DWORD stream=MF_SOURCE_READER_FIRST_AUDIO_STREAM;
 CHECK(reader->SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS,FALSE));
 CHECK(reader->SetStreamSelection(stream,TRUE));
 ComPtr<IMFMediaType> type,actual;CHECK(MFCreateMediaType(&type));
 CHECK(type->SetGUID(MF_MT_MAJOR_TYPE,MFMediaType_Audio));
 CHECK(type->SetGUID(MF_MT_SUBTYPE,MFAudioFormat_PCM));
 CHECK(type->SetUINT32(MF_MT_AUDIO_BITS_PER_SAMPLE,16));
 CHECK(reader->SetCurrentMediaType(stream,nullptr,type.Get()));
 CHECK(reader->GetCurrentMediaType(stream,&actual));
 UINT bits=0;
 CHECK(actual->GetUINT32(MF_MT_AUDIO_BITS_PER_SAMPLE,&bits));if(bits!=16)return E_INVALIDARG;
 CHECK(actual->GetUINT32(MF_MT_AUDIO_NUM_CHANNELS,channels));
 CHECK(actual->GetUINT32(MF_MT_AUDIO_SAMPLES_PER_SECOND,rate));
 for(;;){
  ComPtr<IMFSample> sample; DWORD flags=0;
  CHECK(reader->ReadSample(stream,0,nullptr,&flags,nullptr,&sample));
  if(flags&MF_SOURCE_READERF_ENDOFSTREAM)return S_OK;
  if(flags&(MF_SOURCE_READERF_ERROR|MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED))return E_FAIL;
  if(!sample)continue;
  ComPtr<IMFMediaBuffer> buf;CHECK(sample->ConvertToContiguousBuffer(&buf));
  BYTE* bytes=nullptr;DWORD size=0; CHECK(buf->Lock(&bytes,nullptr,&size));
  int ok=append(data,bytes,size);buf->Unlock();if(!ok)return E_OUTOFMEMORY;
 }
}
