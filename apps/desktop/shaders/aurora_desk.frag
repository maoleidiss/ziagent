#version 460 core
#include <flutter/runtime_effect.glsl>

uniform vec2 uSize;
uniform float uConicAngle;
uniform float uSat;
uniform float uBoost;

uniform vec4 uBase0;
uniform vec4 uBase1;
uniform vec4 uBase2;

uniform vec4 uConicStops;
uniform vec4 uConic0;
uniform vec4 uConic1;
uniform vec4 uConic2;
uniform vec4 uConic3;
uniform vec4 uConic4;

uniform vec4 uOrb0Geom;
uniform vec4 uOrb1Geom;
uniform vec4 uOrb2Geom;
uniform vec4 uOrb3Geom;
uniform vec4 uOrb4Geom;

uniform vec4 uOrb0Inner;
uniform vec4 uOrb1Inner;
uniform vec4 uOrb2Inner;
uniform vec4 uOrb3Inner;
uniform vec4 uOrb4Inner;

uniform vec4 uOrb0Mid;
uniform vec4 uOrb1Mid;
uniform vec4 uOrb2Mid;
uniform vec4 uOrb3Mid;
uniform vec4 uOrb4Mid;

uniform vec4 uOrbMidStops;
uniform float uOrb4MidStop;

out vec4 fragColor;

vec3 adjustSat(vec3 c, float s) {
    float l = dot(c, vec3(0.2126, 0.7152, 0.0722));
    return clamp(mix(vec3(l), c, s), 0.0, 1.0);
}

vec4 sampleConic(float u) {
    float s1 = uConicStops.x;
    float s2 = uConicStops.y;
    float s3 = uConicStops.z;
    float s4 = uConicStops.w;
    if (u < s1) {
        return mix(uConic0, uConic1, u / max(s1, 0.001));
    } else if (u < s2) {
        return mix(uConic1, uConic2, (u - s1) / max(s2 - s1, 0.001));
    } else if (u < s3) {
        return mix(uConic2, uConic3, (u - s2) / max(s3 - s2, 0.001));
    } else if (u < s4) {
        return mix(uConic3, uConic4, (u - s3) / max(s4 - s3, 0.001));
    }
    return mix(uConic4, uConic0, (u - s4) / max(1.0 - s4, 0.001));
}

vec3 blendOrb(vec3 col, vec2 fc, vec4 geom, vec4 inner, vec4 mid, float midStop) {
    vec2 d = (fc - geom.xy) * geom.zw;
    float r = length(d);
    if (r >= 1.0) return col;
    vec4 oc;
    if (r < midStop) {
        oc = mix(inner, mid, r / max(midStop, 0.001));
    } else {
        float k = (r - midStop) / max(1.0 - midStop, 0.001);
        oc = mix(mid, vec4(mid.rgb, 0.0), k);
    }
    return mix(col, oc.rgb, clamp(oc.a, 0.0, 1.0));
}

void main() {
    vec2 fc = FlutterFragCoord().xy;
    vec2 sz = max(uSize, vec2(1.0));

    // 1. 3-stop diagonal base gradient matching core.js createLinearGradient(0, 0, W, H)
    float diagT = clamp(dot(fc, sz) / max(dot(sz, sz), 1.0), 0.0, 1.0);
    vec3 col = diagT < 0.5
        ? mix(uBase0.rgb, uBase1.rgb, diagT * 2.0)
        : mix(uBase1.rgb, uBase2.rgb, (diagT - 0.5) * 2.0);

    // 2. Rotating 6-stop conic gradient centered at (0.46*W, 0.48*H)
    vec2 conicCenter = vec2(0.46 * sz.x, 0.48 * sz.y);
    float ang = atan(fc.y - conicCenter.y, fc.x - conicCenter.x) - uConicAngle;
    float u = fract(ang / 6.28318530718);
    vec4 cg = sampleConic(u);
    col = mix(col, cg.rgb, clamp(cg.a * uBoost, 0.0, 1.0));

    // 3. Exact 5 animated elliptical radial-gradient aurora orbs
    col = blendOrb(col, fc, uOrb0Geom, uOrb0Inner, uOrb0Mid, uOrbMidStops.x);
    col = blendOrb(col, fc, uOrb1Geom, uOrb1Inner, uOrb1Mid, uOrbMidStops.y);
    col = blendOrb(col, fc, uOrb2Geom, uOrb2Inner, uOrb2Mid, uOrbMidStops.z);
    col = blendOrb(col, fc, uOrb3Geom, uOrb3Inner, uOrb3Mid, uOrbMidStops.w);
    col = blendOrb(col, fc, uOrb4Geom, uOrb4Inner, uOrb4Mid, uOrb4MidStop);

    // 4. Subtle saturation calibration + zero-texture procedural tactile grain
    col = adjustSat(col, mix(1.0, uSat, 0.8));
    float grain = fract(sin(dot(floor(fc), vec2(12.9898, 78.233))) * 43758.5453) - 0.5;
    col += grain * 0.012;

    fragColor = vec4(clamp(col, 0.0, 1.0), 1.0);
}
