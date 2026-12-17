// MediaBrowser Spine adapter. Distributed under the corresponding Spine Runtimes license.
#include <spine/spine.h>
#include <spine/SkeletonClipping.h>
#include <spine/extension.h>
#include <stdlib.h>
#include <string.h>
#define API __declspec(dllexport)
void _spAtlasPage_createTexture(spAtlasPage* page,const char* path) {}
void _spAtlasPage_disposeTexture(spAtlasPage* page) {}
char* _spUtil_readFile(const char* path,int* size) { *size=0; return NULL; }
typedef struct {
 spAtlas* atlas;
 spSkeletonData* data;
 spSkeleton* sk;
 spAnimationStateData* conf;
 spAnimationState* state;
 spSkeletonClipping* clip;
} Player;
API void mb_close(Player* p) {
 if(!p)return;
 if(p->clip)spSkeletonClipping_dispose(p->clip);
 if(p->state)spAnimationState_dispose(p->state);
 if(p->conf)spAnimationStateData_dispose(p->conf);
 if(p->sk)spSkeleton_dispose(p->sk);
 if(p->data)spSkeletonData_dispose(p->data);
 if(p->atlas)spAtlas_dispose(p->atlas);
 free(p);
}
API Player* mb_open(const char* atlas,int alen,const unsigned char* raw,int len,int binary){
 Player* p=calloc(1,sizeof(Player));
 p->atlas=spAtlas_create(atlas,alen,"",NULL);
 if(!p->atlas||!p->atlas->pages)goto fail;
 if(binary){
  spSkeletonBinary* r=spSkeletonBinary_create(p->atlas);
  p->data=spSkeletonBinary_readSkeletonData(r,raw,len);
  spSkeletonBinary_dispose(r);
 }else{
  spSkeletonJson* r=spSkeletonJson_create(p->atlas);
  p->data=spSkeletonJson_readSkeletonData(r,(const char*)raw);
  spSkeletonJson_dispose(r);
 }
 if(!p->data||!p->data->bonesCount)goto fail;
 p->sk=spSkeleton_create(p->data);
 p->conf=spAnimationStateData_create(p->data);
 p->state=spAnimationState_create(p->conf);
 p->clip=spSkeletonClipping_create();
 return p;
 fail: mb_close(p);return NULL;
}
API const char* mb_name(Player* p,int kind,int i){
 if(i<0)return NULL;
 if(kind==0)return i<p->data->animationsCount?p->data->animations[i]->name:NULL;
 if(kind==1)return i<p->data->skinsCount?p->data->skins[i]->name:NULL;
 if(kind==2)return i<p->data->slotsCount?p->data->slots[i]->name:NULL;
 return NULL;
}
API void mb_select(Player* p,int track,int i,int repeat){
 if(track<0){
  if(mb_name(p,1,i))spSkeleton_setSkinByName(p->sk,mb_name(p,1,i));
  spSkeleton_setSlotsToSetupPose(p->sk);
 }else if(mb_name(p,0,i))spAnimationState_setAnimationByName(p->state,track,mb_name(p,0,i),repeat);
 else spAnimationState_clearTrack(p->state,track);
}
typedef void (*Draw)(void*,const char*,const char*,float*,float*,int,unsigned short*,int,float*,int);
API void mb_frame_v2(Player* p,float dt,Draw draw,void* ctx){
 spSkeleton* s=p->sk;
 spAnimationState_update(p->state,dt);
 spAnimationState_apply(p->state,s);
#if VERSION!=41
 spSkeleton_update(s,dt);
#endif
#if VERSION>=42
 spSkeleton_updateWorldTransform(s,SP_PHYSICS_UPDATE);
#else
 spSkeleton_updateWorldTransform(s);
#endif
 for(int i=0;i<s->bonesCount;i++){
  spBone* b=s->bones[i];float l=b->data->length;
  float line[]={b->worldX,b->worldY,b->worldX+b->a*l,b->worldY+b->c*l};
  draw(ctx,NULL,b->data->name,line,NULL,4,NULL,0,NULL,-1);
 }
 for(int i=0;i<s->slotsCount;i++){
  if(i)spSkeletonClipping_clipEnd(p->clip,s->drawOrder[i-1]);
  spSlot* slot=s->drawOrder[i]; spAttachment* a=slot->attachment;
  if(!a||!slot->bone->active)continue;
  if(a->type==SP_ATTACHMENT_CLIPPING){spSkeletonClipping_clipStart(p->clip,slot,(spClippingAttachment*)a);continue;}
  float quad[8],*xy=quad,*uv;unsigned short q[]={0,1,2,2,3,0},*idx=q;
  int n=8,t=6;spAtlasRegion* reg;spColor* c;
  if(a->type==SP_ATTACHMENT_REGION){
   spRegionAttachment* r=(spRegionAttachment*)a;
#if VERSION>=41
   spRegionAttachment_computeWorldVertices(r,slot,xy,0,2);
#else
   spRegionAttachment_computeWorldVertices(r,slot->bone,xy,0,2);
#endif
   reg=(spAtlasRegion*)r->rendererObject;uv=r->uvs;c=&r->color;
  }else if(a->type==SP_ATTACHMENT_MESH){
   spMeshAttachment* m=(spMeshAttachment*)a;n=m->super.worldVerticesLength;
   if(n<=0||n>131072)continue;
   xy=malloc(n*sizeof(float));if(!xy)continue;
   spVertexAttachment_computeWorldVertices(&m->super,slot,0,n,xy,0,2);
   reg=(spAtlasRegion*)m->rendererObject;uv=m->uvs;idx=m->triangles;t=m->trianglesCount;c=&m->color;
  }else continue;
  spColor* dark=slot->darkColor;
  float tint[]={c->r*slot->color.r,c->g*slot->color.g,c->b*slot->color.b,c->a*slot->color.a,
                dark?dark->r:0.f,dark?dark->g:0.f,dark?dark->b:0.f};
  if(reg&&reg->page&&uv&&idx&&t>0){
   spSkeletonClipping* clip=p->clip;
   if(spSkeletonClipping_isClipping(clip)){
    spSkeletonClipping_clipTriangles(clip,xy,n,idx,t,uv,2);
    if(clip->clippedTriangles->size)
     draw(ctx,reg->page->name,slot->data->name,clip->clippedVertices->items,clip->clippedUVs->items,clip->clippedVertices->size,clip->clippedTriangles->items,clip->clippedTriangles->size,tint,slot->data->blendMode);
   }else draw(ctx,reg->page->name,slot->data->name,xy,uv,n,idx,t,tint,slot->data->blendMode);
  }
  if(xy!=quad)free(xy);
 }
 spSkeletonClipping_clipEnd2(p->clip);
}
