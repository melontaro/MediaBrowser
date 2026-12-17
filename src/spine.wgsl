struct Vertex {
 @builtin(position) pos: vec4f,
 @location(0) uv: vec2f,
 @location(1) light: vec4f,
 @location(2) dark: vec4f,
}
@group(0) @binding(0) var page: texture_2d<f32>;
@group(0) @binding(1) var bilinear: sampler;
@vertex
fn vertex(@location(0) point: vec4f, @location(1) light: vec4f, @location(2) dark: vec4f) -> Vertex {
 return Vertex(vec4f(point.xy,0.,1.),point.zw,light,dark);
}
@fragment
fn fragment(v:Vertex) -> @location(0) vec4f {
 let t=textureSample(page,bilinear,v.uv);
 let rgb=select(t.rgb*t.a,t.rgb,v.dark.w>0.5);
 let color=(rgb*v.light.rgb+(vec3f(t.a)-rgb)*v.dark.rgb)*v.light.a;
 return vec4f(color,t.a*v.light.a);
}
