#version 300 es
precision highp float;
in vec2 v_local;
flat in vec4 v_color;
flat in vec4 v_shape;
uniform float u_glow;
out vec4 frag;
float segment(vec2 p, vec2 a, vec2 b) {
    vec2 q=p-a, d=b-a;
    return length(q-d*clamp(dot(q,d)/dot(d,d),0.0,1.0));
}
vec2 starPoint(int i, float radius) {
    float a=float(i)*0.6283185307-1.5707963268;
    return vec2(cos(a),sin(a))*radius*((i%2)==0?1.0:0.43);
}
void main() {
    float r=v_shape.z;
    int kind=int(v_shape.x+0.1);
    float d=10000.0;
    float thickness=0.65;
    if (kind==0) {
        for (int i=0;i<10;i++) d=min(d,segment(v_local,starPoint(i,r),starPoint(i+1,r)));
    } else if (kind==1) {
        d=min(segment(v_local,vec2(-r,0.0),vec2(r,0.0)),segment(v_local,vec2(0.0,-r),vec2(0.0,r)));
        thickness=0.45;
    } else if (kind==2) {
        d=max(0.0,length(v_local)-r*0.35); thickness=0.35;
    } else if (kind==3) {
        d=abs(length(v_local)-r); thickness=0.75;
    } else {
        d=max(0.0,segment(v_local,vec2(-v_shape.w,0.0),vec2(v_shape.w,0.0))-r);
        thickness=0.35;
    }
    float aa=max(fwidth(d),0.35);
    float core=1.0-smoothstep(thickness-aa*0.5,thickness+aa,d);
    // Analytic local bloom: no fullscreen blur passes or framebuffer copies.
    float halo=(exp(-d*d/8.0)*0.24+exp(-d*d/32.0)*0.10)*u_glow;
    float alpha=clamp((core+halo)*v_color.a,0.0,1.0);
    if (alpha<0.001) discard;
    vec3 color=mix(v_color.rgb,vec3(1.0),core*0.26);
    frag=vec4(color*alpha,alpha); // premultiplied alpha, compatible with Wayland
}
