//! Per-device pipelines and texture bindings; each callback owns one window's draw data.
use eframe::{
    egui::{self, Mesh, Rect},
    egui_wgpu,
    wgpu::{self, util::DeviceExt},
};
use std::{ops::Range, sync::Arc};
pub struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    layout: wgpu::BindGroupLayout,
    pipelines: [wgpu::RenderPipeline; 4],
    sampler: wgpu::Sampler,
}
pub struct Page {
    group: wgpu::BindGroup,
    pma: bool,
}
pub struct Packet {
    gpu: Arc<Gpu>,
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    commands: Vec<(Arc<Page>, usize, Range<u32>)>,
}
impl egui_wgpu::CallbackTrait for Packet {
    fn paint(
        &self,
        _: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        _: &egui_wgpu::CallbackResources,
    ) {
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
        for (page, index, range) in &self.commands {
            pass.set_pipeline(&self.gpu.pipelines[*index]);
            pass.set_bind_group(0, &page.group, &[]);
            pass.draw_indexed(range.clone(), 0, 0..1);
        }
    }
}
impl Gpu {
    pub fn init(ctx: &egui::Context, state: &egui_wgpu::RenderState) {
        use wgpu::*;
        let device = state.device.clone();
        let layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("Spine atlas"),
            entries: &[
                BindGroupLayoutEntry {
                    binding: 0,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Texture {
                        sample_type: TextureSampleType::Float { filterable: true },
                        view_dimension: TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 1,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Sampler(SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let shader = device.create_shader_module(include_wgsl!("spine.wgsl"));
        let pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[&layout],
            push_constant_ranges: &[],
        });
        let pipelines = std::array::from_fn(|idx| {
            use BlendFactor::*;
            let (src_factor, dst_factor) = match idx {
                1 => (One, One),
                2 => (Dst, OneMinusSrcAlpha),
                3 => (One, OneMinusSrc),
                _ => (One, OneMinusSrcAlpha),
            };
            let blend = BlendState {
                color: BlendComponent {
                    src_factor,
                    dst_factor,
                    operation: BlendOperation::Add,
                },
                alpha: BlendComponent::OVER,
            };
            device.create_render_pipeline(&RenderPipelineDescriptor {
                label: Some("Spine"),
                layout: Some(&pipeline_layout),
                vertex: VertexState {
                    module: &shader,
                    entry_point: Some("vertex"),
                    compilation_options: Default::default(),
                    buffers: &[VertexBufferLayout {
                        array_stride: 48,
                        step_mode: VertexStepMode::Vertex,
                        attributes: &vertex_attr_array![0=>Float32x4,1=>Float32x4,2=>Float32x4],
                    }],
                },
                fragment: Some(FragmentState {
                    module: &shader,
                    entry_point: Some("fragment"),
                    compilation_options: Default::default(),
                    targets: &[Some(ColorTargetState {
                        format: state.target_format,
                        blend: Some(blend),
                        write_mask: ColorWrites::ALL,
                    })],
                }),
                primitive: PrimitiveState::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview: None,
                cache: None,
            })
        });
        let sampler = device.create_sampler(&SamplerDescriptor {
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..Default::default()
        });
        ctx.data_mut(|d| {
            d.insert_temp(
                egui::Id::new("spine-gpu"),
                Arc::new(Self {
                    device,
                    queue: state.queue.clone(),
                    layout,
                    pipelines,
                    sampler,
                }),
            )
        });
    }
    pub fn get(ctx: &egui::Context) -> Option<Arc<Self>> {
        ctx.data(|d| d.get_temp(egui::Id::new("spine-gpu")))
    }
    pub fn page(&self, img: &image::RgbaImage, pma: bool) -> Option<Arc<Page>> {
        use wgpu::*;
        if img.width().max(img.height()) > self.device.limits().max_texture_dimension_2d {
            return None;
        }
        let tex = self.device.create_texture_with_data(
            &self.queue,
            &TextureDescriptor {
                label: Some("Spine page"),
                size: Extent3d {
                    width: img.width(),
                    height: img.height(),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: TextureFormat::Rgba8Unorm,
                usage: TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            util::TextureDataOrder::LayerMajor,
            img,
        );
        let view = tex.create_view(&TextureViewDescriptor::default());
        let group = self.device.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout: &self.layout,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: BindingResource::TextureView(&view),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        Some(Arc::new(Page { group, pma }))
    }
}
#[derive(Default)]
pub struct Batch {
    vertices: Vec<[f32; 12]>,
    indices: Vec<u32>,
    commands: Vec<(Arc<Page>, usize, Range<u32>)>,
}
impl Batch {
    pub fn push(&mut self, r: Rect, mesh: &Mesh, page: &Arc<Page>, (blend, c): (usize, [f32; 7])) {
        let start = self.indices.len() as u32;
        let base = self.vertices.len() as u32;
        self.vertices.extend(mesh.vertices.iter().map(|v| {
            let pos = (v.pos - r.min) / r.size();
            [
                pos.x * 2. - 1.,
                1. - pos.y * 2.,
                v.uv.x,
                v.uv.y,
                c[0],
                c[1],
                c[2],
                c[3],
                c[4],
                c[5],
                c[6],
                page.pma as u8 as f32,
            ]
        }));
        self.indices.extend(mesh.indices.iter().map(|i| base + i));
        let end = self.indices.len() as u32;
        if let Some((last, mode, range)) = self.commands.last_mut() {
            if Arc::ptr_eq(last, page) && *mode == blend {
                range.end = end;
                return;
            }
        }
        self.commands.push((page.clone(), blend, start..end));
    }
    pub fn submit(self, gpu: &Arc<Gpu>, paint: &egui::Painter, r: Rect) {
        if self.indices.is_empty() || !r.is_positive() {
            return;
        }
        let make = |data: &[u8], usage| {
            gpu.device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("Spine draw"),
                    contents: data,
                    usage,
                })
        };
        let packet = Packet {
            gpu: gpu.clone(),
            vertices: make(
                bytemuck::cast_slice(&self.vertices),
                wgpu::BufferUsages::VERTEX,
            ),
            indices: make(
                bytemuck::cast_slice(&self.indices),
                wgpu::BufferUsages::INDEX,
            ),
            commands: self.commands,
        };
        paint.add(egui_wgpu::Callback::new_paint_callback(r, packet));
    }
}
