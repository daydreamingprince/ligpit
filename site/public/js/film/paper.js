/* One sheet of paper, instanced and bent in the shader: drawn, and flattened into its own shadow. */
import * as THREE from '../../vendor/three/three.module.js';
import { shared, LIGHT } from './light.js';

const BEND = /* glsl */`
attribute vec4 aUv, aBend, aFx, aInk, aHit;
uniform float uTime;
/* aHit: how far the blow has pushed in, how close the stamp is, how much the sheet is held to the light. */
/* aBend: curl across, curl along, flutter, phase. The sheet bends; its normal follows. */
vec3 bent(vec2 p, vec2 size){
  float x = p.x, y = p.y;
  float z = aBend.x * (x*x - size.x*size.x*.083) / max(size.x, .01) * 1.6
          + aBend.y * (y*y - size.y*size.y*.083) / max(size.y, .01) * 1.6
          + aBend.z * sin(x * 6. + y * 4.5 + uTime * 6.5 + aBend.w) * (.35 + abs(x) / max(size.x,.01)) * .075
          + aBend.z * sin(y * 9. - uTime * 4.2 + aBend.w * 2.) * .022;
  vec2 q = (p - (aInk.xy - .5) * size) / max(aInk.zw * size * .75, vec2(.001)); // the sheet dips where the rubber lands
  z -= aHit.x * .016 * exp(-dot(q, q));
  return vec3(x, y, z);
}
`;

export function paperSheets(map, stampMap, count) {
  const geo = new THREE.PlaneGeometry(1, 1, 12, 16);
  const attr = (name) => {
    const a = new THREE.InstancedBufferAttribute(new Float32Array(count * 4), 4);
    if (name !== 'aUv' && name !== 'aInk') a.setUsage(THREE.DynamicDrawUsage);
    geo.setAttribute(name, a);
    return a;
  };
  const uv = attr('aUv'), bend = attr('aBend'), fx = attr('aFx'), ink = attr('aInk'), hit = attr('aHit');

  const uniforms = { ...shared, uMap: { value: map }, uStamp: { value: stampMap }, uBlur: { value: 0 } };
  const material = new THREE.ShaderMaterial({
    uniforms,
    side: THREE.DoubleSide,
    alphaToCoverage: true, // cut and torn edges are smoothed like any other edge
    vertexShader: /* glsl */`
      ${BEND}
      varying vec3 vPos, vN; varying vec2 vUv, vAt, vSize; varying vec4 vFx, vInk, vHit;
      void main(){
        /* the instance matrix scales x and y to the sheet's size; bend in that measure */
        vec2 size = vec2(length(instanceMatrix[0].xyz), length(instanceMatrix[1].xyz));
        vec2 p = position.xy * size;
        vec3 b = bent(p, size);
        vec3 bx = bent(p + vec2(.004, 0.), size) - b, by = bent(p + vec2(0., .004), size) - b;
        mat3 rot = mat3(instanceMatrix[0].xyz / size.x, instanceMatrix[1].xyz / size.y, normalize(instanceMatrix[2].xyz));
        vec4 w = modelMatrix * vec4(rot * b + instanceMatrix[3].xyz, 1.);
        vPos = w.xyz; vN = mat3(modelMatrix) * rot * normalize(cross(bx, by));
        vUv = aUv.xy + uv * aUv.zw; vAt = uv; vFx = aFx; vInk = aInk; vHit = aHit; vSize = size;
        gl_Position = projectionMatrix * viewMatrix * w;
      }`,
    fragmentShader: /* glsl */`
      ${LIGHT}
      uniform sampler2D uMap, uStamp; uniform float uBlur;
      varying vec3 vPos, vN; varying vec2 vUv, vAt, vSize; varying vec4 vFx, vInk, vHit;
      void main(){
        vec4 t = texture2D(uMap, vUv, uBlur);
        float cover = clamp((t.a - .5) / max(fwidth(t.a), .001) + .5, 0., 1.);
        if (cover <= 0.) discard;
        vec3 n = normalize(vN);
        vec3 v = normalize(cameraPosition - vPos);
        float back = dot(n, v) < 0. ? 1. : 0.;
        if (back > .5) n = -n;
        vec3 col = t.rgb / max(t.a, .001);
        /* the other side is plain, with a little of the print showing through */
        if (back > .5) col = mix(vec3(.93,.90,.83), col, .14);
        if (vFx.z > 0. && back < .5) {
          vec2 s = (vAt - vInk.xy) / vInk.zw * vec2(2.5, 1.); // in stamp heights, so it can turn squarely
          s = mat2(.995, .1, -.1, .995) * s / vec2(2.5, 1.) + .5;
          if (s.x > 0. && s.x < 1. && s.y > 0. && s.y < 1.) { /* one row of the picture for each drawer's name */
            vec4 ink = texture2D(uStamp, vec2(s.x, (5. - vFx.x + s.y) / 6.)); col = mix(col, ink.rgb / max(ink.a,.001) * col, ink.a * vFx.z * .93); }
        }
        /* the blind's stripes lie softly on paper, so a sheet crossing them does not blink */
        float g = mix(gobo(vPos), .55, mix(.8, 1., vHit.w)); // and lies still on one being taken
        vec3 c = shadeSun(col, vPos, n, 1., g);
        /* sun through the sheet, and a bright lip where the edge turns to the light */
        float through = max(dot(-n, uSunDir), 0.) * g;
        c += col * uSun * vec3(1.15, .8, .5) * through * .85 * (1. - uNight);
        float edge = 1. - smoothstep(0., .035, min(min(vAt.x, 1. - vAt.x), min(vAt.y, 1. - vAt.y)));
        c += (uSun * g * .30 + uLamp * lampCone(vPos) * uNight * .10) * edge;
        /* at night the window gives the far sheets a cool side and an edge, so they keep their shape */
        float moon = .5 + .5 * dot(n, normalize(vec3(.85, .45, .28)));
        c += col * (vec3(.07, .1, .17) * (moon * moon * moon) * 1.5 + vec3(.05, .055, .075)) * uNight; // none of them quite black
        c += vec3(.10, .14, .22) * edge * uNight * (.3 + .7 * moon);
        /* held up, the page is in one steady warm light: no blind stripes, no glint at its edge */
        /* (mixed as proportions, so that out of a dark corner it brightens by even steps) */
        vec3 up = max(col * mix(vec3(.985, .93, .835), vec3(.83, .735, .61), uNight), vec3(1e-4));
        c = pow(max(c, vec3(1e-4)), vec3(1. - vHit.z)) * pow(up, vec3(vHit.z));
        /* the stamp's shadow: wide and faint above the page, small and close as the rubber arrives */
        float soft = mix(.14, .035, vHit.y);
        vec2 off = abs(vAt - vInk.xy - vec2(-.02, -.015)) * vSize - (vInk.zw * .5 * vSize - soft * .5);
        float away = length(max(off, 0.)) + min(max(off.x, off.y), 0.); // from a rounded rubber shape, in or out
        c *= 1. - vHit.y * .26 * (1. - smoothstep(-soft, soft, away));
        gl_FragColor = vec4(c, vFx.w * cover);
      }`
  });

  /* the same sheet pressed along the light onto the desk (mode 0) or the back wall (mode 1) */
  const shadowMaterial = (mode) => new THREE.ShaderMaterial({
    uniforms: { uTime: shared.uTime, uNight: shared.uNight, uSunDir: shared.uSunDir },
    side: THREE.DoubleSide, depthTest: false, depthWrite: false, transparent: true,
    vertexShader: /* glsl */`
      ${BEND}
      uniform vec3 uSunDir; uniform float uNight; varying float vA;
      void main(){
        vec2 size = vec2(length(instanceMatrix[0].xyz), length(instanceMatrix[1].xyz));
        vec3 b = bent(position.xy * size, size);
        mat3 rot = mat3(instanceMatrix[0].xyz / size.x, instanceMatrix[1].xyz / size.y, normalize(instanceMatrix[2].xyz));
        vec3 w = rot * b + instanceMatrix[3].xyz;
        ${mode === 0 ? `
        vec3 d = normalize(mix(vec3(uSunDir.x * .55, .78, uSunDir.z), vec3(-.22, 1., -.1), uNight));
        float t = max(w.y, 0.) / d.y;
        vec3 q = w - d * t;
        vec2 at = vec2((q.x + 4.) / 8., (q.z + 2.) / 4.);` : `
        vec3 d = normalize(mix(vec3(.55, .32, .72), vec3(-.3, .25, .9), uNight));
        float t = max(w.z + 1.75, 0.) / d.z;
        vec3 q = w - d * t;
        vec2 at = vec2((q.x + 4.5) / 9., (q.y + .2) / 4.6);`}
        vA = aFx.w * .95 / (1. + t * ${mode === 0 ? '.55' : '.34'}) * step(-1.7, w.z);
        gl_Position = vec4(at * 2. - 1., 0., 1.);
      }`,
    fragmentShader: 'varying float vA; void main(){ gl_FragColor = vec4(0., 0., 0., vA); }'
  });

  const mesh = new THREE.InstancedMesh(geo, material, count);
  mesh.instanceMatrix.setUsage(THREE.DynamicDrawUsage);
  mesh.frustumCulled = false;
  return { mesh, uv, bend, fx, ink, hit, uniforms, desk: shadowMaterial(0), wall: shadowMaterial(1) };
}
