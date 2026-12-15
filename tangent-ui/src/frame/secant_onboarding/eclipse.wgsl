// Distances are in picture heights, with the origin at the center of the mark.
// seconds, aspect, final dot radius, one texel
@group(0) @binding(0) var<uniform> frame: vec4f;
struct Raster {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
}
@vertex fn vs(@builtin(vertex_index) i:u32) -> Raster {
    let uv=vec2f(f32((i<<1u)&2u), f32(i&2u));
    return Raster(vec4f(uv*vec2f(2,-2)+vec2f(-1,1),0,1),uv);
}

fn hash(p:vec2f)->f32 {
    var a=fract(p.xyx*vec3f(.1031,.1030,.0973));
    a+=dot(a,a.yzx+33.33);
    return fract((a.x+a.y)*a.z);
}
fn noise(p:vec2f)->f32 {
    let i=floor(p);
    let f=fract(p);
    let u=f*f*(3.-2.*f);
    return mix(mix(hash(i),hash(i+vec2f(1,0)),u.x),
               mix(hash(i+vec2f(0,1)),hash(i+1.),u.x),u.y);
}
fn turbulence(q:vec2f)->f32 {
    var p=q;
    var sum=0.;
    var amp=.52;
    for(var i=0; i<5; i++){
        sum+=amp*noise(p);
        p=mat2x2f(1.72,1.14,-1.14,1.72)*p+vec2f(3.1,9.7);
        amp*=.49;
    }
    return sum;
}
fn stars(p:vec2f, n:f32)->f32 {
    let q=p*n;
    let cell=floor(q);
    let s=hash(cell);
    let offset=vec2f(hash(cell+1.5),hash(cell-3.2))*.8+.1;
    return smoothstep(.925,1.,s)*(1.-smoothstep(0.,n*frame.w*1.3+.013,distance(fract(q),offset)));
}

// Turbulent belts curl over the visible hemisphere. Fine striations
// run along the flow and compress naturally as they approach the limb.
fn photosphere(q:vec2f,t:f32,grain:f32)->vec3f {
    let z=sqrt(max(0.,1.-dot(q,q)));
    let projected=q/(.7+.55*z);
    let p=mat2x2f(.94,.34,-.34,.94)*projected;
    let wind=vec2f(t*.042,-t*.016);
    let warp=vec2f(turbulence(p*2.5+wind),turbulence(p*2.2+4.3-wind))-.5;
    let folds=turbulence(p*vec2f(2.9,6.7)+warp*3.3+wind);
    let ridges=turbulence(p*vec2f(7.,24.)+5.*warp+vec2f(1.,3.)*folds-wind*2.);
    let silk=sin(91.*p.y+21.*folds+13.*ridges);
    let heat=clamp(.28+z*.24-.21*p.y+.61*(folds-.5)+.46*(ridges-.5)+.032*silk+.11*grain,0.,1.);
    let ember=mix(vec3f(.79,.15,.052),vec3f(1.,.59,.133),smoothstep(.04,.46,heat));
    let incandescent=vec3f(1.,.973,.773);
    let body=mix(ember,incandescent,smoothstep(.36,.94,heat));
    // As the camera pulls away, the bright high clouds lose contrast first.
    let exposure=smoothstep(2.2,4.5,t);
    return mix(body,vec3f(1.,.92,.62),exposure*(.28+.65*heat));
}

@fragment fn fs(in:Raster)->@location(0) vec4f {
    let t=frame.x;
    let p=(in.uv-.5)*vec2f(frame.y,1.);
    let px=frame.w;
    let grain=hash(floor(in.position.xy))-.5;
    let lift=smoothstep(.0,3.74,t);
    let pull=smoothstep(1.18,4.68,t);
    let fold=smoothstep(3.45,5.12,t);
    let radius=mix(mix(.465,.139,pull),frame.z,fold);
    let center=vec2f(-.105*(1.-lift),(.475-.496*lift)*(1.-fold));
    let q=(p-center)/radius;
    let sun=(length(q)-1.)*radius;
    let planetCenter=vec2f(.22-.33*lift,1.063+.40*lift+.44*pull);
    let radial=p-planetCenter;
    let gap=length(radial)-1.14;
    let lon=atan2(radial.x,-radial.y);
    let shadow=smoothstep(-px,px,gap);
    let cover=1.-smoothstep(-px,px,sun);
    let skyAlpha=1.-smoothstep(3.56,5.02,t);
    var sky=vec3f(.012,.016,.047);
    if skyAlpha>.001 {
        let drift=p*(1.+.34*pull)+vec2f(.02*t,.08*lift);
        let cloud=turbulence(drift*vec2f(2.9,5.)+vec2f(0.,.4));
        let dust=turbulence(drift*vec2f(4.,12.)+vec2f(cloud*1.7,cloud*3.));
        let band=smoothstep(.24,.78,cloud*.57+dust*.43);
        sky+=vec3f(.049,.064,.146)*band*band;
        sky+=vec3f(.78,.84,1.)*(.73*stars(drift,18.)+.33*stars(drift+13.,53.));
        sky+=grain*.032;
    }
    var light=vec3f(0.);
    if sun<px {
        light=photosphere(q,t,grain);
        light=mix(light,vec3f(1.,.77,.29),smoothstep(3.95,5.05,t));
    }
    var color=mix(sky,light,cover);
    // Grazing sunlight scatters through an atmosphere of varying optical
    // thickness. The lit portion follows the curved limb as the sun clears.
    if gap<.22 {
        let depth=sqrt(max(0.,-gap));
        let air=vec2f(lon*6.-t*.047,depth*9.+gap*18.);
        let storm=turbulence(air+vec2f(0.,t*.034));
        let eddy=turbulence(air*vec2f(3.,8.)+storm*4.);
        let tangent=atan2(center.x-planetCenter.x, planetCenter.y-center.y);
        let incidence=max(0.,1.-abs(lon-tangent)*1.65);
        let arc=pow(incidence,3.)*(1.-smoothstep(1.62,3.12,t))*(.08+.92*smoothstep(0.,.56,t));
        let rim=exp(-abs(gap)*175.);
        let scatter=exp(-abs(gap)*17.)*(.29+storm*.71);
        let cold=vec3f(.081,.163,.385)*(scatter+rim);
        let hot=vec3f(1.,.455,.123)*(1.65*rim+.59*scatter)*arc;
        let ocean=vec3f(.005,.008,.026)+vec3f(.074,.109,.226)*storm*eddy;
        let reflection=vec3f(.83,.32,.129)*arc*pow(eddy,3.)*exp(-depth*4.);
        color=mix(ocean+reflection+grain*.018,color,shadow)+cold+hot;
    }
    let alpha=mix(skyAlpha,1.,cover);
    return vec4f(clamp(color,vec3f(0.),vec3f(1.))*alpha,alpha);
}
