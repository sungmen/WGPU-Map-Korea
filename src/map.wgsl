struct Camera { matrix: mat4x4f, settings: vec4f };
@group(0) @binding(0) var<uniform> camera: Camera;
@group(0) @binding(1) var<storage,read> selected: array<u32>;

struct VertexInput {
    @location(0) position: vec3f,
    @location(1) normal: vec3f,
    @location(2) color: vec3f,
    @location(3) id: f32,
};
struct VertexOutput {
    @builtin(position) position: vec4f,
    @location(0) color: vec3f,
    @location(1) normal: vec3f,
    @location(2) @interpolate(flat) id: u32,
};
@vertex fn vs_main(input: VertexInput) -> VertexOutput {
    var output: VertexOutput;
    output.position = camera.matrix * vec4f(input.position, 1.0);
    output.color = input.color;
    output.normal = input.normal;
    output.id = u32(input.id);
    return output;
}
@fragment fn fs_main(input: VertexOutput) -> @location(0) vec4f {
    let light = normalize(vec3f(-0.5,0.9,-0.35));
    let shade = 0.57 + 0.43 * max(dot(normalize(input.normal), light),0.0);
    var color = input.color;
    if (input.id > 0u) {
        if (selected[input.id] > 0u) {
            color = vec3f(0.23,0.10,0.62);
        } else if (camera.settings.x > 0.5) {
            color = mix(color,vec3f(0.70,0.76,0.78),0.60);
        }
    }
    return vec4f(color*shade,1.0);
}
