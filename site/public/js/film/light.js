/* One lighting model for everything in the room, so paper, wood and plaster sit in the same evening. */
import * as THREE from '../../vendor/three/three.module.js';

THREE.ColorManagement.enabled = false; // colours are authored and lit as seen on screen

export const shared = {
  uTime: { value: 0 },
  uSunDir: { value: new THREE.Vector3(0.82, 0.30, 0.19).normalize() },
  uSun: { value: new THREE.Color() },
  uSky: { value: new THREE.Color() },
  uBounce: { value: new THREE.Color() },
  uNight: { value: 0 },
  uLampDir: { value: new THREE.Vector3(-0.62, -0.74, 0.22).normalize() },
  uLampPos: { value: new THREE.Vector3(-2.3, 2.05, -0.55) },
  uLamp: { value: new THREE.Color() },
  uWinX: { value: 3.36 },
  uWin: { value: new THREE.Vector4(-1.45, 1.2, 0.55, 4.0) }, // z from, z to, y from, y to
  uShadowDesk: { value: null },
  uShadowWall: { value: null }
};

export const NOISE = /* glsl */`
float hash(vec2 p){ return fract(sin(dot(p, vec2(127.1,311.7))) * 43758.5453); }
float noise(vec2 p){ vec2 i = floor(p), f = fract(p); f = f*f*(3.-2.*f);
  return mix(mix(hash(i), hash(i+vec2(1,0)), f.x), mix(hash(i+vec2(0,1)), hash(i+vec2(1,1)), f.x), f.y); }
float fbm(vec2 p){ return noise(p)*.55 + noise(p*2.13)*.3 + noise(p*4.71)*.15; }
`;

export const LIGHT = /* glsl */`
uniform vec3 uSunDir, uSun, uSky, uBounce, uLampPos, uLamp, uLampDir;
uniform float uNight, uWinX;
uniform vec4 uWin;
/* Sunlight reaches a point only through the window on the right wall, striped by the blind. */
float gobo(vec3 p){
  float t = (uWinX - p.x) / uSunDir.x;
  if (t < 0.) return 0.;
  vec3 q = p + uSunDir * t;
  float soft = .012 + .022 * t;
  float inside = smoothstep(uWin.x - soft, uWin.x + soft, q.z) * (1. - smoothstep(uWin.y - soft, uWin.y + soft, q.z))
               * smoothstep(uWin.z - soft, uWin.z + soft, q.y) * (1. - smoothstep(uWin.w - soft, uWin.w + soft, q.y));
  float s = fract(q.y / .19);
  float slat = smoothstep(.34 - soft*3., .34 + soft*3., s) * (1. - smoothstep(.93 - soft*3., .93 + soft*3., s));
  float mullion = smoothstep(.02, .02 + soft*2., abs(q.z - (uWin.x + uWin.y) * .5));
  return inside * mix(slat, .62, clamp(soft * 3.2, 0., 1.)) * mullion;
}
/* the desk lamp: a soft cone pointing down and into the desk */
float lampCone(vec3 p){
  vec3 d = p - uLampPos;
  float dist = length(d);
  float c = dot(d / dist, uLampDir);
  return smoothstep(.32, .93, c) * 6.5 / (1. + dist * dist * .55);
}
vec3 shadeSun(vec3 albedo, vec3 p, vec3 n, float shadow, float striped){
  float hemi = n.y * .5 + .5;
  vec3 amb = mix(uBounce, uSky, hemi);
  float sun = clamp(dot(n, uSunDir) * .65 + .35, 0., 1.) * striped * shadow;
  vec3 l = normalize(uLampPos - p);
  float lamp = (max(dot(n, l), 0.) * .9 + .1) * lampCone(p) * uNight * mix(1., shadow, .8);
  return albedo * (amb + uSun * sun + uLamp * lamp);
}
vec3 shade(vec3 albedo, vec3 p, vec3 n, float shadow){ return shadeSun(albedo, p, n, shadow, gobo(p)); }
`;

export const VERT = /* glsl */`
varying vec3 vPos, vN; varying vec2 vUv;
void main(){
  vec4 w = modelMatrix * vec4(position, 1.);
  vPos = w.xyz; vN = normalize(mat3(modelMatrix) * normal); vUv = uv;
  gl_Position = projectionMatrix * viewMatrix * w;
}`;

/* a plain surface: colour or texture, with a choice of grain */
export function surface({ color = '#ffffff', map = null, kind = 0, shadow = 0, side = THREE.FrontSide, gloss = 0, wear = 0 } = {}) {
  return new THREE.ShaderMaterial({
    side,
    uniforms: { ...shared, uColor: { value: new THREE.Color(color) }, uMap: { value: map }, uKind: { value: kind }, uRecv: { value: shadow }, uGlow: { value: 0 }, uGloss: { value: gloss }, uWear: { value: wear } },
    vertexShader: VERT,
    fragmentShader: /* glsl */`
      ${NOISE}${LIGHT}
      varying vec3 vPos, vN; varying vec2 vUv;
      uniform vec3 uColor; uniform sampler2D uMap, uShadowDesk, uShadowWall; uniform int uKind, uRecv; uniform float uGlow, uGloss, uWear;
      float soft(sampler2D s, vec2 uv, float r){
        float a = 0.;
        for (int i = 0; i < 9; i++){
          float an = float(i) * 2.399, rr = sqrt((float(i)+.5)/9.) * r;
          a += texture2D(s, uv + vec2(cos(an), sin(an)) * rr).a;
        }
        return a / 9.;
      }
      void main(){
        vec3 n = normalize(vN) * (gl_FrontFacing ? 1. : -1.);
        vec3 col = uColor;
        float spec = 0.;
        if (uKind == 3) col = texture2D(uMap, vUv).rgb;
        if (uKind == 1) { /* wood: long grain, boards, a worn varnish */
          vec2 g = vec2(vPos.x * .55, vPos.z * 7.);
          float ring = fbm(g + vec2(fbm(vPos.xz * 1.3) * 2.2, 0.));
          float fine = noise(vec2(vPos.x * 9., vPos.z * 130.));
          float board = hash(vec2(floor((vPos.z + 4.) / .62), 3.));
          col *= .74 + .5 * ring + .10 * fine + (board - .5) * .16;
          col *= 1. - .35 * (1. - smoothstep(.0, .006, abs(fract((vPos.z + 4.) / .62) - .5) * .62));
          vec3 v = normalize(cameraPosition - vPos);
          vec3 h = normalize(v + uSunDir), hl = normalize(v + normalize(uLampPos - vPos));
          spec = pow(max(dot(n, h), 0.), 60.) * gobo(vPos) * .35 + pow(max(dot(n, hl), 0.), 50.) * lampCone(vPos) * uNight * .09;
        }
        if (uKind == 2) col *= .93 + .12 * fbm(vPos.xy * 9. + vPos.z * 7.) + .03 * noise(vPos.xy * 90. + vPos.z * 80.);
        if (uWear > 0.) {
          /* uneven colour, and a few rubbed places where hands and years have been */
          vec3 at = vPos * 11.;
          float mottle = fbm(at.xy + at.z), rub = smoothstep(.62, .82, fbm(at.zx * 2.3 + at.y * 1.7));
          col *= 1. + (mottle - .5) * .34 * uWear;
          col = mix(col, col * 1.45 + .05, rub * uWear * .7);
        }
        float shadow = 1.;
        if (uRecv == 1) shadow = 1. - .72 * soft(uShadowDesk, vec2((vPos.x + 4.) / 8., (vPos.z + 2.) / 4.), .016);
        if (uRecv == 2) shadow = 1. - .6 * soft(uShadowWall, vec2((vPos.x + 4.5) / 9., (vPos.y + .2) / 4.6), .012);
        vec3 c = shade(col, vPos, n, shadow);
        if (uRecv == 1) {
          /* contact shade where the cabinet and the wall meet the desk */
          float cab = smoothstep(.0, .32, max(abs(vPos.x) - 2.55, max(vPos.z + .62, 0.)));
          c *= mix(.52, 1., cab) * mix(.7, 1., smoothstep(-1.75, -1.2, vPos.z));
        }
        if (uRecv == 2) c *= mix(.62, 1., smoothstep(0., .7, vPos.y)) * mix(.8, 1., smoothstep(0., .9, uWinX - vPos.x));
        if (uGloss > 0.) {
          vec3 v = normalize(cameraPosition - vPos);
          vec3 h = normalize(v + uSunDir), hl = normalize(v + normalize(uLampPos - vPos));
          /* a glint, and the room caught along the turning edge */
          spec += (pow(max(dot(n, h), 0.), 40.) * gobo(vPos) * .6 + pow(max(dot(n, hl), 0.), 40.) * lampCone(vPos) * uNight * .12 + .03) * uGloss;
          c += (uSky * .5 + uBounce * .2) * pow(1. - abs(dot(n, v)), 3.) * uGloss * .8;
        }
        gl_FragColor = vec4(c + spec * (uNight > .5 ? uLamp : uSun + .12) * shadow + col * uGlow, 1.);
      }`
  });
}
