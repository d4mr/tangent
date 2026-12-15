//! The opening is a single GPU pass on Secant's own device. Only the
//! presenting overlay owns a target, released as soon as the mark takes over.
use secant::gpu::{GpuContext, wgpu::*};
use secant::prelude::ExternalTexture;

pub(crate) struct Eclipse {
    pub texture: ExternalTexture,
    pub view: TextureView,
    pipeline: RenderPipeline,
    params: Buffer,
    bindings: BindGroup,
    size: [u32; 2],
    last: Option<[f32; 4]>,
}

impl Eclipse {
    pub fn new(ctx: &GpuContext, size: [u32; 2]) -> Self {
        let device = &ctx.device;
        let label = Some("Tangent · eclipse");
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label,
            source: ShaderSource::Wgsl(include_str!("eclipse.wgsl").into()),
        });
        let format = TextureFormat::Rgba8Unorm;
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label,
            layout: None,
            vertex: VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: PrimitiveState::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(ColorTargetState {
                    format,
                    blend: None,
                    write_mask: ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let params = device.create_buffer(&BufferDescriptor {
            label,
            size: 16,
            usage: BufferUsages::COPY_DST | BufferUsages::UNIFORM,
            mapped_at_creation: false,
        });
        let bindings = device.create_bind_group(&BindGroupDescriptor {
            label,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[BindGroupEntry {
                binding: 0,
                resource: params.as_entire_binding(),
            }],
        });
        let [width, height] = size;
        let view = device
            .create_texture(&TextureDescriptor {
                label,
                size: Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format,
                usage: TextureUsages::TEXTURE_BINDING | TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            })
            .create_view(&TextureViewDescriptor::default());
        Self {
            texture: ExternalTexture::new(width, height),
            view,
            pipeline,
            params,
            bindings,
            size,
            last: None,
        }
    }

    pub fn draw(&mut self, ctx: &GpuContext, t: f32, w: f32, h: f32) {
        let data = [
            t,
            w / h,
            (h * 0.16).clamp(64., 124.) * 0.095 / h,
            1. / self.size[1] as f32,
        ];
        if self.last == Some(data) {
            return;
        }
        self.last = Some(data);
        ctx.queue
            .write_buffer(&self.params, 0, &data.map(f32::to_ne_bytes).concat());
        let mut encoder = ctx
            .device
            .create_command_encoder(&CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("Eclipse"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &self.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Clear(Color::TRANSPARENT),
                        store: StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bindings, &[]);
            pass.draw(0..3, 0..1);
        }
        ctx.queue.submit([encoder.finish()]);
    }
}
