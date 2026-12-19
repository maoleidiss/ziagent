#version 460 core
// 1:1 移植自 Open Design 移动端原型 WebGL2 3D 动态形象片元着色器（Flutter Impeller Vulkan/Metal 原生直出）。
#include <flutter/runtime_effect.glsl>

uniform vec2 uSize;
uniform vec2 uTilt;
uniform vec2 uGaze;
uniform float uBlinkL;
uniform float uBlinkR;
uniform float uHappy;
uniform float uBrowL;
uniform float uBrowR;
uniform float uMouthOpen;
uniform float uSmile;
uniform float uConfused;
uniform vec3 uRimColor;
uniform float uAura;
uniform sampler2D uTex;

out vec4 fragColor;

const vec2 EX = vec2(0.9856, -0.1693);
const vec2 EY = vec2(0.1693, 0.9856);
const vec2 CL = vec2(0.372, 0.525);
const vec2 CR = vec2(0.634, 0.480);
const vec2 CM = vec2(0.537, 0.707);

float invStep(float lo, float hi, float x) {
  return 1.0 - smoothstep(lo, hi, x);
}

float sampleDepth(vec2 uv) {
  vec2 d = uv - vec2(0.505, 0.515);
  float fx = dot(d, EX);
  float fy = dot(d, EY);
  float cr = length(vec2(fx / 0.260, fy / 0.290));
  float dep = 0.22 + 0.52 * sqrt(max(0.0, 1.0 - min(1.0, cr * cr)));
  dep += 0.18 * exp(-(fx * fx) / 0.0018 - ((fy - 0.095) * (fy - 0.095)) / 0.009);
  float ax = abs(fx) - 0.115;
  dep += 0.09 * exp(-(ax * ax) / 0.0060 - ((fy - 0.082) * (fy - 0.082)) / 0.0050);
  dep -= 0.055 * (exp(-dot(uv - CL, uv - CL) / 0.0018) + exp(-dot(uv - CR, uv - CR) / 0.0018));
  dep += 0.08 * invStep(-0.24, -0.04, fy) * exp(-(fx * fx) / 0.048);
  vec2 db = uv - vec2(0.71, 0.77);
  dep += 0.18 * exp(-dot(db, db) / 0.014);
  dep -= 0.15 * smoothstep(0.17, 0.30, fy);
  return clamp(dep, 0.05, 1.0);
}

vec4 evalEye(
  vec2 puv,
  vec2 center,
  float rx,
  float ry,
  float blinkVal,
  vec2 skinAnchor,
  out float lidBlend,
  out vec3 lidRgb,
  out float lashAlpha
) {
  vec2 d = puv - center;
  float lx = dot(d, EX);
  float ly = dot(d, EY);
  float nx = lx / rx;
  float ny = ly / ry;
  float r2 = nx * nx + ny * ny;

  lidBlend = 0.0;
  lidRgb = vec3(0.0);
  lashAlpha = 0.0;
  if (r2 >= 1.12) return vec4(puv, 0.0, 0.0);

  float wEye = invStep(0.30, 1.12, r2);
  float wGaze = invStep(0.15, 0.76, r2) * (1.0 - blinkVal * 0.85);
  vec2 gazeShift = (uGaze.x * 0.0082 * EX + uGaze.y * 0.0052 * EY) * wGaze;
  float happyPush = uHappy * 0.0085 * smoothstep(-0.1, 0.7, ny) * wEye;
  float yShut = 0.004 + 0.005 * (nx * nx) - 0.004 * uHappy;
  float lidY = mix(-ry * 1.15, yShut, blinkVal);

  vec2 outUv = puv - gazeShift + EY * happyPush;
  if (blinkVal > 0.01) {
    float comp = mix(1.0, 0.72, blinkVal);
    outUv -= EY * (blinkVal * 0.005 * smoothstep(lidY, max(lidY + 0.002, ry), ly) * comp);
    float aboveLid = invStep(lidY - 0.0022, lidY + 0.0032, ly);
    float sideFade = invStep(0.36, 1.05, r2);
    lidBlend = aboveLid * sideFade * smoothstep(0.02, 0.14, blinkVal);
    vec3 topSkin = texture(uTex, skinAnchor).rgb;
    vec3 shadeSkin = topSkin * vec3(0.95, 0.91, 0.89);
    lidRgb = mix(topSkin, shadeSkin, smoothstep(-0.020, 0.012, ly));
    float lashCurve = lidY + 0.0022 * (nx * nx) - 0.0025 * uHappy * (1.0 - nx * nx);
    float distLash = abs(ly - lashCurve);
    float taper = invStep(0.42, 1.0, abs(nx));
    lashAlpha = invStep(0.0016, 0.0048, distLash) * taper * smoothstep(0.18, 0.48, blinkVal);
  }
  return vec4(outUv, wEye, 1.0);
}

void main() {
  vec2 vUv = FlutterFragCoord().xy / max(uSize, vec2(1.0));
  float d0 = sampleDepth(vUv);
  vec2 puvRaw = vUv - uTilt * (d0 - 0.36) * 0.024;
  float inBounds = step(0.001, puvRaw.x) * step(puvRaw.x, 0.999) * step(0.001, puvRaw.y) * step(puvRaw.y, 0.999);
  vec2 puv = clamp(puvRaw, 0.001, 0.999);

  float eps = 0.0045;
  float dX = sampleDepth(puv + vec2(eps, 0.0)) - sampleDepth(puv - vec2(eps, 0.0));
  float dY = sampleDepth(puv + vec2(0.0, eps)) - sampleDepth(puv - vec2(0.0, eps));
  vec3 N = normalize(vec3(-dX * 2.4, -dY * 2.4, 1.0));

  vec2 uvSample = puv;
  if (abs(uBrowL) > 0.01 || abs(uBrowR) > 0.01) {
    vec2 dBL = puv - vec2(0.369, 0.448);
    vec2 nBL = vec2(dot(dBL, EX) / 0.062, dot(dBL, EY) / 0.022);
    vec2 dBR = puv - vec2(0.613, 0.408);
    vec2 nBR = vec2(dot(dBR, EX) / 0.066, dot(dBR, EY) / 0.022);
    float wBL = invStep(0.2, 1.1, dot(nBL, nBL));
    float wBR = invStep(0.2, 1.1, dot(nBR, nBR));
    uvSample += EY * (uBrowL * 0.0075 * wBL + uBrowR * 0.0075 * wBR);
  }

  float lidBlendL = 0.0;
  float lashAlphaL = 0.0;
  vec3 lidRgbL = vec3(0.0);
  vec4 eyeResL = evalEye(uvSample, CL, 0.056, 0.032, uBlinkL, vec2(0.366, 0.485), lidBlendL, lidRgbL, lashAlphaL);
  if (eyeResL.w > 0.5) uvSample = eyeResL.xy;

  float lidBlendR = 0.0;
  float lashAlphaR = 0.0;
  vec3 lidRgbR = vec3(0.0);
  vec4 eyeResR = evalEye(uvSample, CR, 0.052, 0.030, uBlinkR, vec2(0.628, 0.442), lidBlendR, lidRgbR, lashAlphaR);
  if (eyeResR.w > 0.5) uvSample = eyeResR.xy;

  vec2 dm = puv - CM;
  float mlx = dot(dm, EX);
  float mly = dot(dm, EY);
  float mnx = mlx / 0.056;
  float mr2 = mnx * mnx + (mly / 0.022) * (mly / 0.022);
  float wMouth = invStep(0.25, 1.2, mr2);
  if (wMouth > 0.001) {
    float smileLift = (mnx * mnx) * 0.0046 * uSmile;
    float puzzledTilt = mnx * 0.0028 * uConfused;
    float speakDrop = uMouthOpen * 0.0055 * smoothstep(-0.004, 0.012, mly) * (1.0 - min(1.0, abs(mnx)));
    uvSample += EY * ((smileLift + puzzledTilt - speakDrop) * wMouth);
  }

  vec4 tex = texture(uTex, clamp(uvSample, 0.001, 0.999));
  vec3 col = tex.rgb;
  if (lidBlendL > 0.001) col = mix(col, lidRgbL, lidBlendL);
  if (lashAlphaL > 0.001) col = mix(col, vec3(0.35, 0.19, 0.11), lashAlphaL * 0.92);
  if (lidBlendR > 0.001) col = mix(col, lidRgbR, lidBlendR);
  if (lashAlphaR > 0.001) col = mix(col, vec3(0.35, 0.19, 0.11), lashAlphaR * 0.92);

  if (uMouthOpen > 0.04) {
    float openH = 0.0052 * uMouthOpen;
    float mOpenR = (mlx * mlx) / (0.023 * 0.023) + ((mly - 0.002) * (mly - 0.002)) / (openH * openH + 0.00001);
    float openAlpha = (1.0 - smoothstep(0.45, 1.05, mOpenR)) * smoothstep(0.04, 0.25, uMouthOpen);
    col = mix(col, vec3(0.77, 0.42, 0.37), openAlpha * 0.85);
  }

  if (uHappy > 0.02) {
    vec2 dFace = puv - vec2(0.505, 0.515);
    float fx = dot(dFace, EX);
    float fy = dot(dFace, EY);
    float blush = exp(-((abs(fx) - 0.125) * (abs(fx) - 0.125)) / 0.0038 - ((fy - 0.078) * (fy - 0.078)) / 0.0024);
    col = mix(col, vec3(1.0, 0.67, 0.58), blush * 0.22 * uHappy);
  }

  vec3 L = normalize(vec3(-0.32 + uTilt.x * 0.95, -0.45 + uTilt.y * 0.95, 0.88));
  float diff = dot(N, L) * 0.5 + 0.5;
  col *= mix(0.88, 1.005, diff);

  vec3 V = vec3(0.0, 0.0, 1.0);
  vec3 H = normalize(L + V);
  float skinLum = dot(tex.rgb, vec3(0.299, 0.587, 0.114));
  float skinGuard = invStep(0.58, 0.84, skinLum);
  float spec = pow(max(dot(N, H), 0.0001), 36.0) * 0.055 * skinGuard;
  float fresnel = pow(max(1.0 - max(N.z, 0.0), 0.0001), 3.2);
  col += vec3(1.0, 0.95, 0.90) * spec;
  col += uRimColor * (fresnel * 0.14 * min(1.2, uAura));
  col = pow(clamp(col, 0.0, 1.0), vec3(1.035));

  fragColor = vec4(col * tex.a, tex.a) * inBounds;
}
