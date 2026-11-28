#version 300 es
precision highp float;
layout(location=0) in vec2 a_center;
layout(location=1) in vec2 a_extent;
layout(location=2) in vec4 a_color;
layout(location=3) in vec4 a_shape; // kind, angle, radius, extra
uniform vec2 u_origin;
uniform vec2 u_logical;
out vec2 v_local;
flat out vec4 v_color;
flat out vec4 v_shape;
void main() {
    vec2 corner = vec2((gl_VertexID & 1) == 0 ? -1.0 : 1.0, gl_VertexID < 2 ? -1.0 : 1.0);
    v_local = corner*a_extent;
    float c=cos(a_shape.y), s=sin(a_shape.y);
    vec2 p=a_center + mat2(c,s,-s,c)*v_local - u_origin;
    gl_Position=vec4(p.x/u_logical.x*2.0-1.0, 1.0-p.y/u_logical.y*2.0, 0.0, 1.0);
    v_color=a_color; v_shape=a_shape;
}
