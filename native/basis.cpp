#include "basisu_transcoder.h"
extern "C" __declspec(dllexport) int mb_basis(const unsigned char* bytes, unsigned n, unsigned char* rgba,unsigned w,unsigned h){
 static const bool ready=[](){basist::basisu_transcoder_init();return true;}();
 if(!ready)return 0;
 basist::ktx2_transcoder tx;
 if(!tx.init(bytes,n)||tx.get_width()!=w||tx.get_height()!=h||!tx.start_transcoding())return 0;
 return tx.transcode_image_level(0,0,0,rgba,w*h,basist::transcoder_texture_format::cTFRGBA32)?1:0;
}
