struct Camera { matrix: mat4x4f };
struct LayerSettings { values: vec4f };
@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var<storage,read> selected_flags: array<u32>;
@group(0) @binding(2) var<uniform> settings: LayerSettings;

struct VertexInput {
    @location(0) position: vec3f,
    @location(1) normal: vec4f,
    @location(2) color: vec4f,
    @location(3) id: f32,
};
struct VertexOutput {
    @builtin(position) position: vec4f,
    @location(0) color: vec4f,
    @location(1) normal: vec3f,
    @location(2) @interpolate(flat) id: f32,
    @location(3) skirt: f32,
};
@vertex fn vs_main(input: VertexInput) -> VertexOutput {
    var output: VertexOutput;
    output.position = camera.matrix * vec4f(input.position, 1.0);
    output.color = input.color;
    output.normal = input.normal.xyz;
    output.id = input.id;
    output.skirt = input.normal.w;
    return output;
}
struct InstanceInput {
    @location(4) bounds: vec4f,
    @location(5) ground: vec4f,
    @location(6) heights: vec2f,
    @location(7) color: vec4f,
    @location(8) source_tile: u32,
};
@vertex fn vs_instance(cube: VertexInput, instance: InstanceInput) -> VertexOutput {
    let x=mix(instance.bounds.x,instance.bounds.z,cube.position.x);
    let z=mix(instance.bounds.y,instance.bounds.w,cube.position.z);
    let north=mix(instance.ground.x,instance.ground.z,cube.position.x);
    let south=mix(instance.ground.y,instance.ground.w,cube.position.x);
    let y=mix(north,south,cube.position.z)+mix(instance.heights.x,instance.heights.y,cube.position.y);
    var output: VertexOutput;
    output.position=camera.matrix*vec4f(x,y,z,1.0);
    if instance.source_tile>=arrayLength(&selected_flags) || selected_flags[instance.source_tile]==0u {
        output.position=vec4f(2.0,2.0,2.0,1.0);
    }
    output.color=instance.color;
    output.normal=cube.normal.xyz;
    output.id=-1.0;
    output.skirt=0.0;
    return output;
}
struct InstanceV2Input {
    @location(4) bounds: vec4f,
    @location(5) floor: vec4f,
    @location(6) roof: vec4f,
    @location(7) color: vec4f,
    @location(8) source_slot: u32,
};
@vertex fn vs_instance_v2(cube: VertexInput, instance: InstanceV2Input) -> VertexOutput {
    let x=mix(instance.bounds.x,instance.bounds.z,cube.position.x);
    let z=mix(instance.bounds.y,instance.bounds.w,cube.position.z);
    let low=mix(mix(instance.floor.x,instance.floor.z,cube.position.x),mix(instance.floor.y,instance.floor.w,cube.position.x),cube.position.z);
    let high=mix(mix(instance.roof.x,instance.roof.z,cube.position.x),mix(instance.roof.y,instance.roof.w,cube.position.x),cube.position.z);
    var output: VertexOutput;
    output.position=camera.matrix*vec4f(x,mix(low,high,cube.position.y),z,1.0);
    output.color=instance.color;output.normal=cube.normal.xyz;output.id=-1.0;output.skirt=0.0;
    return output;
}
fn slope_color(normal: vec3f) -> vec3f {
    let angle=degrees(atan2(length(normal.xz),abs(normal.y)));
    let green=vec3f(0.18,0.64,0.36);
    let yellow=vec3f(0.98,0.83,0.20);
    let orange=vec3f(0.98,0.46,0.16);
    let red=vec3f(0.87,0.15,0.19);
    if angle<=15.0 {return mix(green,yellow,angle/15.0);}
    if angle<=30.0 {return mix(yellow,orange,(angle-15.0)/15.0);}
    return mix(orange,red,clamp((angle-30.0)/15.0,0.0,1.0));
}
@fragment fn fs_main(input: VertexOutput) -> @location(0) vec4f {
    // Interpolation is positive throughout both skirt triangle interiors,
    // including faces whose first vertex belongs to the visible grid. Keep
    // normal depth writes to seal LOD cracks, while leaving the map unchanged.
    if input.skirt>0.0 {return vec4f(0.0);}
    let normal = normalize(input.normal);
    let light = normalize(vec3f(-0.5,0.9,-0.35));
    let shade = 0.53 + 0.47 * max(dot(normal, light),0.0);
    var brightness = mix(shade, 1.0, settings.values.y);
    let contour = input.id < -2.5;
    var opacity = select(settings.values.x,min(0.85,settings.values.x*3.55),contour);
    var base=input.color.xyz;
    // SurfaceStyle in renderer.rs. The terrain light comes from the
    // north-west at a lower angle to reveal opposing faces of the ridges.
    if settings.values.w == 2.0 && !contour {
        let terrain_light = normalize(vec3f(-0.64, 0.55, -0.53));
        let facing = max(dot(normal, terrain_light), 0.0);
        brightness = 0.54 + 0.61 * facing;
        // The horizontal component of the unit normal is sin(slope angle).
        // Soften only the paint on flatter ground (5–25 degrees).
        let relief = smoothstep(0.08716, 0.42262, length(normal.xz));
        opacity *= mix(0.58, 1.0, relief);
    } else if settings.values.w == 1.0 && !contour {
        base = slope_color(input.normal);
    }
    var color=base*select(brightness,1.0,contour);
    var alpha=opacity*input.color.w;
    if settings.values.z>0.5 && input.id>0.0 {
        let feature=u32(input.id);
        if feature<arrayLength(&selected_flags) && selected_flags[feature]!=0u {
            color=mix(color,vec3f(0.05,0.55,1.0),0.78);
            alpha=max(alpha,min(0.92,settings.values.x*1.15));
        }
    }
    return vec4f(color,alpha);
}
