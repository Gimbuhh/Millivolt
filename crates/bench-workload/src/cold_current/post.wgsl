// HDR RGB and linear camera depth share one attachment.
@group(0) @binding(0) var hdr: texture_2d<f32>;
@group(0) @binding(1) var smp: sampler;

fn sample_at(p: vec2i) -> vec4f {
    return textureLoad(hdr,clamp(p,vec2i(0),vec2i(textureDimensions(hdr))-1),0);
}

// The effects below reach a fixed distance in full-size (2560-wide) pixels, so a smaller
// picture looks the same. The full size reads exact texels; smaller sizes filter between them.
fn sample_off(pixel: vec2i, offset: vec2f, scale: f32) -> vec4f {
    if (scale >= 1.) {
        return sample_at(pixel + vec2i(offset));
    }
    let size = vec2f(textureDimensions(hdr));
    let uv = clamp((vec2f(pixel) + .5 + offset * scale) / size, vec2f(0), vec2f(1));
    return textureSampleLevel(hdr,smp,uv,0.);
}

@fragment fn resolve(@builtin(position) pos: vec4f, @location(0) @interpolate(flat) quality: u32) -> @location(0) vec4f {
    let pixel = vec2i(pos.xy);
    let center = sample_at(pixel);
    let scale = f32(textureDimensions(hdr).x) / 2560.;
    var bloom = vec3f(0);
    var shadow = 0.;
    var dir = vec2f(1,0);
    // Compare opposing samples to avoid shadowing a continuous sloped surface.
    let taps = select(12,24,quality==1u);
    for(var i=0; i<taps; i++){
        let step = round(dir*(1.5+f32(i)*9.36/f32(taps)));
        let a = sample_off(pixel,step,scale);
        let b = sample_off(pixel,-step,scale);
        let delta = (center.w-vec2f(a.w,b.w))/max(.1,center.w);
        let blocked = smoothstep(vec2f(.001),vec2f(.016),delta)
                    * (1.-smoothstep(vec2f(.05),vec2f(.21),delta));
        shadow += max(blocked.x,blocked.y)*smoothstep(.0,.012,delta.x+delta.y);
        bloom += max(a.rgb-1.,vec3f(0))+max(b.rgb-1.,vec3f(0));
        dir = vec2f(-.737*dir.x-.676*dir.y,.676*dir.x-.737*dir.y);
    }
    shadow *= 12./f32(taps);
    bloom *= 12./f32(taps);
    let uv = pos.xy/vec2f(textureDimensions(hdr))-.5;
    let c = (center.rgb*exp(-shadow*.115) + bloom*.005)*(1.-.7*dot(uv,uv));
    let mapped = (c*(2.51*c+.03))/(c*(2.43*c+.59)+.14);
    return vec4f(mapped,1);
}
