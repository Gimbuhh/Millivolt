struct Pose {
    camera: mat4x4f,
    params: vec4f,
    motion: array<mat4x4f, 32>,
}
@group(0) @binding(0) var<uniform> pose: Pose;

@group(0) @binding(1) var shadow_map: texture_depth_2d;
@group(0) @binding(2) var shadow_filter: sampler_comparison;

// Fixed light space prevents texel shimmer as the camera travels.
// Start the hall projection below the roof, at the skylights.
fn light_space(p: vec3f) -> vec3f {
    if pose.params.z == 2. {
        let q = p - vec3f(-2,22,12);
        return vec3f((q.x+.46*q.z)/16.,(q.y+.28*q.z)/17.,-q.z/20.);
    }
    let q = p - vec3f(-3,-8,4);
    return vec3f((q.x-.5*q.z)/25.,(q.y+.66*q.z)/25.,.5-q.z/60.);
}

fn world_point(v: vec3f,a: vec4f,b: vec4f,c: vec4f,d: vec4f) -> vec3f {
    return (pose.motion[u32(d.w)] * vec4f(mat3x3f(a.xyz,b.xyz,c.xyz)*v + d.xyz,1)).xyz;
}

@vertex fn shadow_vs(@location(0) v: vec3f, @location(4) a: vec4f,
                     @location(5) b: vec4f, @location(6) c: vec4f,
                     @location(7) d: vec4f) -> @builtin(position) vec4f {
    return vec4f(light_space(world_point(v,a,b,c,d)),1);
}

fn visibility(p: vec3f,n: vec3f) -> f32 {
    let q = light_space(p+n*.018);
    let uv = q.xy*vec2f(.5,-.5)+.5;
    let edge = max(abs(q.x),abs(q.y));
    let inside = (1.-smoothstep(.88,1.,edge))*smoothstep(0.,.04,q.z)*(1.-smoothstep(.94,1.,q.z));
    let lit = textureSampleCompareLevel(shadow_map,shadow_filter,uv,q.z-.0004);
    return mix(1.,lit,inside);
}

struct Surface {
    @builtin(position) clip: vec4f,
    @location(0) point: vec3f,
    @location(1) normal: vec3f,
    @location(2) color: vec3f,
    @location(3) finish: vec4f,
}

@vertex fn vs(@location(0) v: vec3f, @location(1) n: vec4f,
              @location(2) color: vec4f, @location(3) finish: vec4f,
              @location(4) a: vec4f, @location(5) b: vec4f,
              @location(6) c: vec4f, @location(7) d: vec4f) -> Surface {
    let motion = pose.motion[u32(d.w)];
    let basis = mat3x3f(a.xyz, b.xyz, c.xyz);
    let p = world_point(v,a,b,c,d);
    let scale2 = vec3f(dot(a.xyz,a.xyz), dot(b.xyz,b.xyz), dot(c.xyz,c.xyz));
    let normal = (motion * vec4f(basis * (n.xyz / max(scale2,vec3f(1e-10))), 0)).xyz;
    let eye = p - pose.camera[3].xyz;
    let z = -dot(eye, pose.camera[2].xyz);
    let xy = vec2f(dot(eye,pose.camera[0].xyz), dot(eye,pose.camera[1].xyz)*16./9.);
    return Surface(vec4f(xy*pose.params.x,(z-.05)*1.0000625,z),p,normalize(normal),color.rgb,finish);
}

fn hash(p: vec2f) -> f32 {
    var q = fract(p.xyx * vec3f(.1031,.103,.0973));
    q += dot(q,q.yzx+33.33);
    return fract((q.x+q.y)*q.z);
}

fn noise(p: vec2f) -> f32 {
    let i = floor(p);
    let t = smoothstep(vec2f(0),vec2f(1),fract(p));
    return mix(mix(hash(i),hash(i+vec2f(1,0)),t.x),
               mix(hash(i+vec2f(0,1)),hash(i+1.),t.x),t.y);
}

const sun = vec3f(.216,.964,.155);
const amber = vec3f(1.,.44,.14);
const arc = vec3f(.08,.68,1.);

struct LensVertex {
    @builtin(position) clip: vec4f,
    @location(0) @interpolate(flat) quality: u32,
}
@vertex fn full_screen(@builtin(vertex_index) i: u32, @builtin(instance_index) quality: u32) -> LensVertex {
    return LensVertex(triangle(i), quality);
}

// Stable world-space particles driven by the baked camera timeline.
@vertex fn mote_vs(@builtin(vertex_index) v: u32, @builtin(instance_index) id: u32) -> @builtin(position) vec4f {
    let seed = vec2f(f32(id % 256u), f32(id / 256u));
    let r = vec3f(hash(seed), hash(seed.yx+7.), hash(seed+21.));
    let center = vec3f(0.,select(-8.,22.,pose.params.z==2.),6.);
    let p = center + (fract(r+pose.params.y*vec3f(.015,0.,-.04))-.5)*vec3f(32.,36.,16.);
    let eye = p-pose.camera[3].xyz;
    let z = -dot(eye,pose.camera[2].xyz);
    let xy = vec2f(dot(eye,pose.camera[0].xyz),dot(eye,pose.camera[1].xyz));
    let size = min(.006,max(z,0.)*.001);
    let corner = array<vec2f,3>(vec2f(-1.,-.35),vec2f(.7,-.6),vec2f(.25,1.))[v];
    return vec4f((xy+corner*size)*vec2f(1.,16./9.)*pose.params.x,(z-.05)*1.0000625,z);
}
@fragment fn mote_fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    return vec4f(.43,.64,.78,1./pos.w);
}
fn triangle(i: u32) -> vec4f {
    return vec4f(select(-1.,3.,i==1u),select(-1.,3.,i==2u),1,1);
}

struct Sky {
    @builtin(position) clip: vec4f,
    @location(0) xy: vec2f,
}
@vertex fn sky_vs(@builtin(vertex_index) i: u32) -> Sky {
    let clip = triangle(i);
    return Sky(clip,clip.xy*vec2f(1,9./16.));
}
@fragment fn sky_fs(@location(0) xy: vec2f) -> @location(0) vec4f {
    let ray = normalize(pose.camera[0].xyz*xy.x + pose.camera[1].xyz*xy.y - pose.camera[2].xyz*pose.params.x);
    let halo = length(ray-sun);
    let cloud = noise(ray.xy/max(.06,ray.z)*vec2f(4,12));
    let haze = mix(vec3f(1.65,.85,.53),vec3f(.19,.39,.66),smoothstep(.0,.48,ray.z+.04*cloud));
    return vec4f(haze + vec3f(1,.68,.38)*(.012/(.009+halo*halo)+40.*(1.-smoothstep(.013,.015,halo))),800.);
}

fn lamp(delta: vec3f, n: vec3f, eye: vec3f, rough: f32, metal: f32, base: vec3f) -> vec3f {
    let l = normalize(delta);
    let h = normalize(l+eye);
    let gloss = pow(max(dot(n,h),0.),mix(185.,12.,rough));
    let spec = mix(vec3f(.15),base,metal);
    return max(0.,dot(n,l)) * (base*(1.-.6*metal)+gloss*spec*4.)/(1.+.055*dot(delta,delta));
}

// Integrate a moving density field only where the view ray crosses a vent.
fn plume(origin: vec3f, ray: vec3f, limit: f32, vent: vec3f, size: vec3f) -> f32 {
    let o = (origin-vent)/size;
    let r = ray/size;
    let a = dot(r,r);
    let t = -dot(o,r)/a;
    let near = o+t*r;
    let half_len = sqrt(max(0.,(1.-dot(near,near))/a));
    let start = max(0.,t-half_len);
    let end = min(limit,t+half_len);
    if end<=start {return 0.;}
    var amount = 0.;
    let flow = pose.params.y;
    for(var i=0; i<10; i++) {
        let q = o+r*mix(start,end,(f32(i)+.5)*.1);
        let uv = vec2f(q.x+q.y*.63+sin(q.z*3.-flow)*.13,q.z-flow*.43);
        let field = noise(uv*3.)*.63+noise(uv*7.+vec2f(flow*.3,0))*.37;
        amount += (1.-dot(q,q))*smoothstep(.24,.76,field);
    }
    return amount*(end-start)*.1;
}

@fragment fn fs(s: Surface) -> @location(0) vec4f {
    let p = s.point;
    let v = pose.camera[3].xyz-p;
    let eye = normalize(v);
    var n = normalize(s.normal);
    if dot(n,eye)<0. {n = -n;}
    let kind = round(s.finish.w*255.);
    let metal = s.finish.x;
    let rough = s.finish.y;
    var base = s.color;
    let uv = p.xy+p.z*vec2f(.65,.95);
    if kind==1. || kind==2. {
        let grain = noise(uv*.64)*.55 + noise(uv*3.)*.28 + noise(uv*12.)*.17;
        let snow = smoothstep(.47,.68,n.z+grain*.58-.22);
        base = mix(base,vec3f(.79,.87,.99),snow);
    }
    if kind==3. {
        n = normalize(n+.12*vec3f(noise(uv*4.+pose.params.y)-.5,noise(uv*6.-pose.params.y)-.5,0));
    }
    if kind==5. {
        let wear = noise(uv*3.)*.62+noise(uv*30.)*.38;
        base *= mix(vec3f(.31,.21,.17),vec3f(1.,.88,.8),wear);
    }
    let key = visibility(p,n);
    let reflected = reflect(-eye,n);
    let edge = pow(1.-clamp(dot(n,eye),0.,1.),4.);
    let hall = smoothstep(7.,10.,p.y)*smoothstep(1.,6.,pose.camera[3].y);
    let lock = smoothstep(-3.,-1.,p.y)*(1.-hall)*(1.-smoothstep(1.7,2.,abs(p.x+6.)));
    let out_weight = (1.-lock)*(1.-hall);
    let sky = smoothstep(-.25,.78,reflected.z);
    let light = vec3f(.68,.84,1.);
    var col = base * (.06+.08*n.z+.09*sky*metal+.05*metal+.09*out_weight);
    col += (.08+edge)*light*(.025+.12*sky)*metal;
    col += out_weight * (light*lamp(vec3f(3,-4,6),n,eye,rough,metal,base)*(.65+3.75*key)
                + vec3f(1,.7,.41)*lamp(sun,n,eye,rough,metal,base)*2.);
    if kind==4. {
        col = mix(vec3f(.003,.042,.08),light*.48,edge+.18*sky);
    }

    // Long ceiling strips and footlights follow the transfer tunnel.
    let strip = vec3f(-6,p.y+1.,4.1)-p;
    let tint = mix(amber,arc,smoothstep(-1.,4.,p.y));
    col += lock*(light+tint)*lamp(strip,n,eye,rough,metal,base)*1.6;
    col += lock*arc*lamp(vec3f(-6,p.y,1.1)-p,n,eye,rough,metal,base)*.8;

    // Skylights, hot pipe bank and blue arc along the turbine bore.
    let turbine = p.xz-vec2f(2,5.31);
    let ring = vec3f(normalize(turbine)*3.9-turbine,20.5-p.y).xzy;
    col += hall*(light*lamp(vec3f(-4,p.y+2.,12)-p,n,eye,rough,metal,base)*(1.8+12.*key)
        + amber*lamp(vec3f(-6,16,6)-p,n,eye,rough,metal,base)*6.
        + arc*lamp(ring,n,eye,rough,metal,base)*3.);
    col *= mix(1.,.68+.32*key,hall+out_weight);
    col += base*s.finish.z*10.;
    // Approximate the reflected light strips in world space, including the
    // reflection of the warm guide lamps in the wet bridge deck.
    let r = reflected;
    let ceil_hit = p + r * (4.55-p.z)/max(.02,r.z);
    let lamp_line = abs(fract((ceil_hit.y+2.55)/2.03+.5)-.5);
    let panel = exp(-1.3*pow(abs(ceil_hit.x+6.),2.)) * exp(-12.*lamp_line*lamp_line);
    let reflected_lamp = p + r * (1.25-p.z)/max(.02,r.z);
    let lamp_x = mix(2.08,1.54,hall);
    let guide = abs(abs(reflected_lamp.x+6.)-lamp_x);
    let gaps = abs(fract((reflected_lamp.y-hall*23.)*.25+.5)-.5);
    let span = exp(-guide*guide*13.-gaps*gaps*18.);
    let bore = abs(length(turbine+r.xz*1.5)-3.9);
    let shine = metal*(.25+edge)*(1.-rough);
    let streak = pow(max(0.,dot(r,normalize(vec3f(-.5,.4,.8)))),13.);
    col *= .66 + .09*noise(uv*16.);
    let wet = (1.-smoothstep(.05,.13,abs(p.z-.635)))*(1.-smoothstep(1.3,1.5,abs(p.x+6.)));
    col *= 1.-wet*.59;
    col += shine*(lock*panel*(tint+light)*max(r.z,0.)*3.
        + (1.-lock)*span*amber*max(n.z,0.)*wet*1.7
        + hall*(arc*exp(-bore*bore*4.)*.52 + light*streak*2.7));
    let mist = mix(vec3f(.46,.51,.57),vec3f(.18,.24,.31),hall);
    let density = mix(.0008,.008,hall)+.0015*max(0.,-p.z);
    let distance = length(v);
    var result = mix(max(col,vec3f(0)),mist,1.-exp(-density*distance));
    if pose.camera[3].y>1. && p.y>12. {
        let origin = pose.camera[3].xyz;
        // Accumulate scattered light along the camera ray, using the same
        // occluders as the metalwork. Fade at the lock and roof boundaries.
        let reach = min(32.,distance);
        var scattered = 0.;
        for(var j=0; j<16; j++) {
            let q = origin-eye*(reach*(f32(j)+.5)/16.);
            let skylight = q.xy + vec2f(-.46,-.28)*(12.-q.z);
            let beam = exp(-.28*(skylight.x+6.)*(skylight.x+6.));
            let bays = abs(fract((skylight.y-1.)/6.+.5)-.5);
            scattered += beam * (1.-smoothstep(.21,.41,bays))
                * smoothstep(9.,11.,q.y) * smoothstep(1.,9.,q.z)
                * visibility(q,vec3f(0));
        }
        result += light*scattered*reach*.0016;
        let bank = vec3f(1.7,1.25,1.6);
        let basin = vec3f(1.25,1.1,1.9);
        let warm = plume(origin,-eye,distance,vec3f(-7.96,22,4.11),bank)
                 + plume(origin,-eye,distance,vec3f(-7.96,32,4.11),bank);
        let cool = plume(origin,-eye,distance,vec3f(-2.58,21.3,.08),basin)
                 + plume(origin,-eye,distance,vec3f(5,21.3,.01),basin);
        result = mix(result,vec3f(.79,.65,.53),1.-exp(-warm*.44));
        result = mix(result,vec3f(.27,.58,.77),1.-exp(-cool*.45));
    }
    return vec4f(result,1./s.clip.w);
}
