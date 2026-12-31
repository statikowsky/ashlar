// Draws one frame of a film: a picture of the app on a window that stands above
// a print, seen through a lens. It is a small ray tracer in WebGL. `draw.mjs`
// opens this page and asks for each frame.
//
// The window is the plane z = 0, and its size is in points of the app. The print
// is a plane below it, and the folder in the film `local` is a plane above it.

const VERTEX = `#version 300 es
void main() {
  vec2 p = vec2((gl_VertexID << 1) & 2, gl_VertexID & 2);
  gl_Position = vec4(p * 2. - 1., 0, 1);
}`;

const LENS = `#version 300 es
precision highp float;
precision highp int;
uniform vec2 size;
uniform vec3 eye, ahead, right, up;
uniform float view, focus, aperture; // the angle, the sharp distance and the size of the lens
uniform int first, count; // the rays of this step
uniform sampler2D windowPicture, folderPicture, printPicture;
uniform vec2 windowSize;
uniform vec4 folder; // its place and its size
uniform float folderZ;
uniform bool hasFolder;
uniform float printZ, printWidth, printLight;
uniform vec2 printPlace;
uniform vec2 lampPlace;
uniform float lampSize;
out vec4 color;

const float FRINGE = .002;   // the colors come apart a little at the edge of the picture
const float FRINGE_Z = .011; // and in front of and behind the sharp distance
const float DOTS = .55;      // how much the dots of the screen show
const float PITCH = 1.5;     // the size of a dot
const float SHINE = .4;      // bright parts of the screen shine

float perPixel;

uint mixed(uint x) {
  x ^= x >> 16; x *= 0x7feb352du;
  x ^= x >> 15; x *= 0x846ca68bu;
  return x ^ x >> 16;
}
/** The distance to a box with round corners; less than 0 is in the box. */
float box(vec2 p, vec2 at, vec2 full, float corner) {
  vec2 q = abs(p - at - full * .5) - full * .5 + corner;
  return length(max(q, 0.)) + min(max(q.x, q.y), 0.) - corner;
}
/** The red, green and blue parts of the dots of a screen. */
vec3 dots(vec2 p) {
  float x = fract(p.x / PITCH) * 3.;
  vec3 d = abs(vec3(x) - vec3(.5, 1.5, 2.5));
  vec3 part = 1. - smoothstep(.2, 1.05, min(d, 3. - d));
  float y = abs(fract(p.y / PITCH) - .5) * 2.;
  return mix(vec3(1), part * (1. - smoothstep(.62, 1.12, y)) * 2.05, DOTS);
}
/** The light of a screen, from the picture on it. */
vec3 screen(sampler2D picture, vec2 p, float wide, float pixel) {
  float level = log2(max(pixel * float(textureSize(picture, 0).x) / wide, 1.)) - .7;
  vec3 light = textureLod(picture, p, level).rgb;
  float bright = dot(light, vec3(.3, .6, .1));
  return light * (1. + SHINE * bright * bright);
}
float lamp(vec2 p) {
  float d = length(p - lampPlace) / lampSize;
  return exp(-d * d);
}
vec3 trace(vec3 from, vec3 ray) {
  if (hasFolder) {
    float t = (folderZ - from.z) / ray.z;
    vec2 p = (from + ray * t).xy;
    float edge = box(p, folder.xy, folder.zw, 12.);
    if (edge < 0.) {
      vec2 at = p - folder.xy;
      vec3 light = screen(folderPicture, at / folder.zw, folder.z, perPixel * t) + .05 * smoothstep(-1.4, -.2, edge);
      return light * dots(at) * (.25 + .75 * lamp(p));
    }
  }
  float t = -from.z / ray.z;
  vec2 p = (from + ray * t).xy;
  float edge = box(p, vec2(0), windowSize, 11.);
  if (edge < 0.) {
    vec3 light = screen(windowPicture, p / windowSize, windowSize.x, perPixel * t) + .07 * smoothstep(-1.3, -.2, edge);
    // The shadow of the folder.
    if (hasFolder) light *= mix(.12, 1., smoothstep(-34., 40., box(p, folder.xy + vec2(4, 26), folder.zw, 12.)));
    return light * dots(p) * (.1 + .9 * lamp(p)) + vec3(.0016, .0017, .0019);
  }
  t = (printZ - from.z) / ray.z;
  p = (from + ray * t).xy;
  vec2 full = vec2(textureSize(printPicture, 0));
  float level = log2(max(perPixel * t * full.x / printWidth, 1.)) - .5;
  vec3 paper = textureLod(printPicture, (p - printPlace) / printWidth * vec2(1, full.x / full.y), level).rgb;
  // The shadow of the window.
  float shadow = smoothstep(-90., 150., box(p, vec2(10, 50), windowSize, 11.));
  return paper * printLight * mix(.05, 1., shadow) * (.12 + .88 * lamp(p * .8 + lampPlace * .2));
}
void main() {
  perPixel = 2. * view / size.y;
  uvec2 pixel = uvec2(gl_FragCoord.xy);
  uint seed = mixed(pixel.x + mixed(pixel.y));
  vec4 start = vec4(mixed(seed), mixed(seed + 1u), mixed(seed + 2u), mixed(seed + 3u)) / 4294967296.;
  vec3 sum = vec3(0);
  for (int i = first; i < first + count; i++) {
    vec4 chance = fract(start + float(i) * vec4(.8566748838545029, .733891856627126, .6287067210378087, .5385972572236101));
    vec2 at = (vec2(pixel) + chance.zw) / size * 2. - 1.;
    at.x *= size.x / size.y;
    float turn = chance.y * 6.2831853;
    vec2 lens = sqrt(chance.x) * aperture * vec2(cos(turn), sin(turn));
    vec3 from = lens.x * right + lens.y * up;
    for (int part = 0; part < 3; part++) {
      float side = float(part - 1);
      vec2 v = at * (1. + FRINGE * side * dot(at, at)) * view;
      vec3 sharp = (ahead + v.x * right + v.y * up) * focus * (1. + FRINGE_Z * side);
      vec3 ray = normalize(sharp - from);
      if (ray.z < -.02) sum[part] += trace(eye + from, ray)[part];
    }
  }
  color = vec4(sum, float(count));
}`;

/** The mean light, at half the size: the glow comes from smaller and smaller copies of it. */
const HALF = `#version 300 es
precision highp float;
uniform sampler2D light;
out vec4 color;
void main() {
  ivec2 p = ivec2(gl_FragCoord.xy) * 2;
  vec4 sum = texelFetch(light, p, 0) + texelFetch(light, p + ivec2(1, 0), 0) + texelFetch(light, p + ivec2(0, 1), 0) + texelFetch(light, p + ivec2(1, 1), 0);
  color = vec4(sum.rgb / sum.a, 1);
}`;

const PICTURE = `#version 300 es
precision highp float;
uniform sampler2D light, small;
uniform vec2 size;
uniform int number;
uniform float exposure;
out vec4 color;
const float GRAIN = .012;
uint mixed(uint x) {
  x ^= x >> 16; x *= 0x7feb352du;
  x ^= x >> 15; x *= 0x846ca68bu;
  return x ^ x >> 16;
}
float chance(ivec2 p) {
  uint a = mixed(uint(p.x) + mixed(uint(p.y) + mixed(uint(number))));
  return (float(a) + float(mixed(a + 7u))) / 4294967296. - 1.;
}
void main() {
  ivec2 p = ivec2(gl_FragCoord.xy);
  vec2 at = gl_FragCoord.xy / size;
  vec4 sum = texelFetch(light, p, 0);
  vec3 glow = vec3(0);
  for (int level = 1; level < 6; level++) {
    vec2 near = 1.2 / vec2(textureSize(small, level));
    vec3 soft = vec3(0);
    for (int k = 0; k < 9; k++) soft += textureLod(small, at + vec2(k % 3 - 1, k / 3 - 1) * near, float(level)).rgb * (k == 4 ? .25 : k % 2 == 1 ? .125 : .0625);
    glow += soft * (level < 4 ? .22 : .17);
  }
  vec3 c = (sum.rgb / sum.a * .945 + glow * .055) * exposure;
  c *= mix(1., 1. - smoothstep(.35, 1.75, length(at * 2. - 1.)), .6); // darker at the edge
  c = c * (1. + c / 9.) / (1. + c * .32); // bright parts stay in the range, as on film
  c = pow(max(c, 0.), vec3(1. / 2.2));
  float grain = .6 * chance(p) + .25 * (chance(p + ivec2(1, 0)) + chance(p + ivec2(0, 1)));
  color = vec4(c + grain * GRAIN * (.45 + .55 * smoothstep(0., .25, dot(c, vec3(.3, .6, .1)))), 1);
}`;

// The films

const [DEGREE, TURN] = [Math.PI / 180, Math.PI * 2];
const load = async (name) => createImageBitmap(await (await fetch(`pictures/${name}.webp`)).blob(), { colorSpaceConversion: 'none' });
const ease = (x) => {
  const t = Math.min(1, Math.max(0, x));
  return t * t * t * (t * (t * 6 - 15) + 10);
};
const sheet = (width, height) => new OffscreenCanvas(width, height).getContext('2d');

/** The values at a time, between moments `[time, ...values]`. The last moment goes back to the first one. */
function path(moments, length, time) {
  const last = moments.at(-1);
  let [from, to, t] = [last, [moments[0][0] + length, ...moments[0].slice(1)], time];
  if (t < moments[0][0]) t += length;
  else {
    const next = moments.findIndex(([at]) => t < at);
    if (next > 0) [from, to] = [moments[next - 1], moments[next]];
  }
  const share = ease((t - from[0]) / (to[0] - from[0]));
  return from.slice(1).map((value, i) => value + (to[i + 1] - value) * share);
}

/** The buttons of the window: the system draws them, so they are not in a picture of the app. */
function lights(page) {
  for (const [x, color] of [[21, '#ff5f57'], [41, '#febc2e'], [61, '#28c840']]) {
    page.fillStyle = color;
    page.beginPath();
    page.arc(x * 3, 25 * 3, 6 * 3, 0, 7);
    page.fill();
  }
}

// Each film has its `length` in seconds, the time `first` of its first frame, and
// `over`, the seconds in which its end goes softly into its start. `paint(time)`
// paints the window and says with a text what is on it. `look(time)` is the camera.
const FILMS = {
  async local() {
    const [length, first] = [12, 1.7];
    const pictures = Object.fromEntries(await Promise.all([11, 13, 15].map(async (n) => [n, await load(`local-${n}`)])));
    const [page, folder] = [sheet(2400, 1323), sheet(1596, 816)];
    folder.drawImage(await load('folder'), 0, 0, 1596, 816);
    // The part of the copy that is done.
    const done = (time) => {
      const steps = [[0, 0.745], [1.303, 0.77], [6.515, 0.96], [8.6, 1]];
      const next = steps.findIndex(([at]) => time < at);
      if (next < 0) return 1;
      const [[a, p], [b, q]] = [steps[next - 1], steps[next]];
      return p + ((q - p) * (time - a)) / (b - a);
    };
    return {
      length, first, over: 1.5, size: [800, 441], window: page.canvas, folder: folder.canvas, print: await load('print-wall'),
      paint(time) {
        const part = done(time);
        const name = part >= 1 ? 15 : part >= 0.88 ? 13 : 11;
        page.drawImage(pictures[name], 0, 0, 2400, 1323);
        lights(page);
        if (part < 1) {
          // The app has only some steps of this line in the pictures, so it is drawn here.
          const fill = (color, x, y, w, h) => { page.fillStyle = color; page.fillRect(x * 3, y * 3, w * 3, h * 3); };
          fill('#191919', 15, 392, 218, 24);
          fill('#191919', 150, 412, 83, 18);
          fill('#2e2e2e', 16, 397, 216, 2);
          fill('#e6e6e6', 16, 397, 216 * part, 2);
          Object.assign(page, { font: '36px -apple-system', letterSpacing: '.45px', textAlign: 'right', fillStyle: '#8c8c8c' });
          page.fillText(`Files ${Math.floor(part * 100)} %`, 231.6 * 3, 424 * 3);
        }
        return `${name} ${part}`;
      },
      look(time) {
        const turn = (TURN * (time - first)) / length;
        return {
          target: [266, 226], distance: 1190 - 9 * (1 - Math.cos(turn)), elevation: 36 + 0.45 * Math.sin(turn), azimuth: -32 + 1.1 * Math.sin(turn), roll: -3,
          focus: path([[1.7, 165, 238], [6, 165, 238], [9.2, 188, 312], [10.4, 188, 312]], length, time), aperture: 20,
          folder: [284, 206, 400, 204.5], folderZ: 40 + 0.8 * Math.sin(turn),
          printZ: -330, printWidth: 1700, printPlace: [-560, -700], printLight: 0.75, exposure: 1.45, lamp: [250, 225], lampSize: 400,
        };
      },
    };
  },

  async like() {
    const length = 14;
    const page = sheet(2700, 1923);
    page.drawImage(await load('like'), 0, 0);
    lights(page);
    return {
      length, first: 0, over: 0, size: [900, 641], window: page.canvas, print: await load('print-jellyfish'),
      paint: () => 'the same',
      look(time) {
        const turn = (TURN * time) / length;
        const away = 1 - Math.cos(turn);
        return {
          target: [405 + 5 * away, 225], distance: 1280 - 10 * away, elevation: 36 + 0.5 * Math.sin(turn), azimuth: 27 + 1.2 * Math.sin(turn), roll: 3,
          focus: path([[0.5, 430, 215], [2.5, 430, 215], [6.5, 560, 262], [8.5, 560, 262], [13, 430, 215]], length, time), aperture: 21,
          printZ: -360, printWidth: 1700, printPlace: [-420, -900], printLight: 0.55, exposure: 1.4, lamp: [420, 230], lampSize: 470,
        };
      },
    };
  },

  async search() {
    const [length, words, fade] = [13, 'the moon over the sea', 0.7];
    const [fields, ...pictures] = await Promise.all(['search-fields', 'search-0', 'search-3', 'search-8', 'search-21'].map(load));
    const page = sheet(2700, 1923);
    // The time of each letter, a little uneven as with a real person.
    const letters = [];
    let at = 1.9;
    for (let i = 0; i < words.length; i += 1) {
      letters.push(at);
      at += 0.17 + 0.05 * Math.abs(Math.sin(i * 2.7 + 1)) + (words[i] === ' ' ? 0.09 : 0);
    }
    // The app has new results after each letter. Here they change softly, and only
    // after "the", after "the moon" and at the end: all of them make the film restless.
    const results = [[3, -9], [0, 0], [1, letters[2] + 0.1], [2, letters[7] + 0.1], [3, letters[20] + 0.15]];
    return {
      length, first: 11.4, over: 0, size: [900, 641], window: page.canvas, print: await load('print-flowers'),
      paint(time) {
        const count = letters.filter((letter) => time >= letter).length;
        const now = results.findLastIndex(([, from]) => time >= from);
        const share = now ? ease(Math.min(1, (time - results[now][1]) / fade)) : 1;
        page.drawImage(pictures[results[share < 1 ? now - 1 : now][0]], 0, 0);
        if (share < 1) {
          page.globalAlpha = share;
          page.drawImage(pictures[results[now][0]], 0, 0);
          page.globalAlpha = 1;
        }
        page.drawImage(fields, 0, count * 147, 2700, 147, 0, 0, 2700, 147);
        lights(page);
        return `${count} ${now} ${share.toFixed(3)}`;
      },
      look(time) {
        const turn = (TURN * (time - 1)) / length;
        const [x, y, distance] = path([[1.2, 208, 92, 775], [6.2, 218, 96, 775], [9.4, 214, 126, 860], [10.8, 214, 126, 860]], length, time);
        return {
          target: [x, y], distance, elevation: 36 + 0.4 * Math.sin(turn), azimuth: -27 + Math.sin(turn), roll: -3,
          focus: path([[0.9, 215, 25], [2, 215, 25], [6.3, 285, 27], [9, 190, 135], [10.8, 190, 135]], length, time), aperture: 15,
          printZ: -330, printWidth: 1300, printPlace: [-420, -700], printLight: 0.8, exposure: 1.5, lamp: [x - 5, y - 35], lampSize: 430,
        };
      },
    };
  },
};

// The drawing

/** Prepares a film. Gives its length; then `frame(time, number)` draws one frame. */
window.prepare = async (name, width, height, rays) => {
  const film = await FILMS[name]();
  const canvas = document.querySelector('canvas');
  Object.assign(canvas, { width, height });
  const gl = canvas.getContext('webgl2', { preserveDrawingBuffer: true, antialias: false });
  gl.getExtension('EXT_color_buffer_float');
  gl.getExtension('EXT_float_blend');

  const program = (code) => {
    const it = gl.createProgram();
    for (const [type, source] of [[gl.VERTEX_SHADER, VERTEX], [gl.FRAGMENT_SHADER, code]]) {
      const shader = gl.createShader(type);
      gl.shaderSource(shader, source);
      gl.compileShader(shader);
      if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) throw Error(gl.getShaderInfoLog(shader));
      gl.attachShader(it, shader);
    }
    gl.linkProgram(it);
    const places = new Map();
    const place = (key) => places.get(key) ?? places.set(key, gl.getUniformLocation(it, key)).get(key);
    return {
      use: () => gl.useProgram(it),
      float: (key, ...values) => gl[`uniform${values.length}f`](place(key), ...values),
      int: (key, value) => gl.uniform1i(place(key), value),
    };
  };
  const texture = (unit, options) => {
    gl.activeTexture(gl.TEXTURE0 + unit);
    gl.bindTexture(gl.TEXTURE_2D, gl.createTexture());
    for (const [key, value] of Object.entries(options)) gl.texParameteri(gl.TEXTURE_2D, gl[`TEXTURE_${key}`], gl[value]);
  };
  const target = (unit, levels, format, w, h, options) => {
    texture(unit, options);
    gl.texStorage2D(gl.TEXTURE_2D, levels, gl[format], w, h);
    const buffer = gl.createFramebuffer();
    gl.bindFramebuffer(gl.FRAMEBUFFER, buffer);
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, gl.getParameter(gl.TEXTURE_BINDING_2D), 0);
    return buffer;
  };
  const put = (unit, picture) => {
    gl.activeTexture(gl.TEXTURE0 + unit);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.SRGB8_ALPHA8, gl.RGBA, gl.UNSIGNED_BYTE, picture);
    gl.generateMipmap(gl.TEXTURE_2D);
  };

  const [lens, halve, picture] = [LENS, HALF, PICTURE].map(program);
  const smooth = (wrap) => ({ MIN_FILTER: 'LINEAR_MIPMAP_LINEAR', WRAP_S: wrap, WRAP_T: wrap });
  const [WINDOW, FOLDER, PRINT, LIGHT, SMALL] = [0, 1, 2, 3, 4];
  texture(WINDOW, smooth('CLAMP_TO_EDGE'));
  texture(FOLDER, smooth('CLAMP_TO_EDGE'));
  if (film.folder) put(FOLDER, film.folder);
  texture(PRINT, smooth('MIRRORED_REPEAT'));
  put(PRINT, film.print);
  const [w, h] = [width >> 1, height >> 1];
  const lightBuffer = target(LIGHT, 1, 'RGBA32F', width, height, { MIN_FILTER: 'NEAREST', MAG_FILTER: 'NEAREST' });
  const smallBuffer = target(SMALL, 7, 'RGBA16F', w, h, smooth('CLAMP_TO_EDGE'));

  let shown = null;
  const show = (time) => {
    const what = film.paint(time);
    if (what !== shown) put(WINDOW, film.window);
    shown = what;
  };

  window.frame = async (seconds, number) => {
    const time = (seconds + film.first) % film.length;
    const at = film.look(time);
    const [e, a, r] = [at.elevation * DEGREE, at.azimuth * DEGREE, at.roll * DEGREE];
    const back = [Math.cos(e) * Math.sin(a), Math.cos(e) * Math.cos(a), Math.sin(e)];
    const eye = [...at.target, 0].map((value, i) => value + back[i] * at.distance);
    const flat = [Math.cos(a), -Math.sin(a), 0];
    const steep = [-Math.sin(e) * Math.sin(a), -Math.sin(e) * Math.cos(a), Math.cos(e)];
    const sum = (one, x, two, y) => one.map((value, i) => value * x + two[i] * y);

    lens.use();
    lens.float('size', width, height);
    lens.float('eye', ...eye);
    lens.float('ahead', ...back.map((value) => -value));
    lens.float('right', ...sum(flat, Math.cos(r), steep, Math.sin(r)));
    lens.float('up', ...sum(steep, Math.cos(r), flat, -Math.sin(r)));
    lens.float('view', Math.tan(12 * DEGREE));
    lens.float('focus', [...at.focus, 0].reduce((all, value, i) => all - (value - eye[i]) * back[i], 0));
    lens.float('aperture', at.aperture);
    lens.int('windowPicture', WINDOW);
    lens.int('folderPicture', FOLDER);
    lens.int('printPicture', PRINT);
    lens.float('windowSize', ...film.size);
    lens.int('hasFolder', film.folder ? 1 : 0);
    if (film.folder) {
      lens.float('folder', ...at.folder);
      lens.float('folderZ', at.folderZ);
    }
    lens.float('printZ', at.printZ);
    lens.float('printWidth', at.printWidth);
    lens.float('printPlace', ...at.printPlace);
    lens.float('printLight', at.printLight);
    lens.float('lampPlace', ...at.lamp);
    lens.float('lampSize', at.lampSize);
    gl.bindFramebuffer(gl.FRAMEBUFFER, lightBuffer);
    gl.viewport(0, 0, width, height);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.ONE, gl.ONE);
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT);
    const trace = (from, to) => {
      for (let i = from; i < to; i += 4) {
        lens.int('first', i);
        lens.int('count', 4);
        gl.drawArrays(gl.TRIANGLES, 0, 3);
        if (i % 32 === 0) gl.flush();
      }
    };
    // At the start of the loop, some rays still see the end of it.
    const old = time < film.over ? Math.round((rays / 4) * (1 - ease(time / film.over))) * 4 : 0;
    if (old) {
      show(time + film.length);
      trace(0, old);
    }
    if (old < rays) {
      show(time);
      trace(old, rays);
    }

    gl.disable(gl.BLEND);
    gl.bindFramebuffer(gl.FRAMEBUFFER, smallBuffer);
    gl.viewport(0, 0, w, h);
    halve.use();
    halve.int('light', LIGHT);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
    gl.activeTexture(gl.TEXTURE0 + SMALL);
    gl.generateMipmap(gl.TEXTURE_2D);

    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.viewport(0, 0, width, height);
    picture.use();
    picture.int('light', LIGHT);
    picture.int('small', SMALL);
    picture.int('number', number + 1);
    picture.float('size', width, height);
    picture.float('exposure', at.exposure);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
    if (gl.getError()) throw Error('WebGL has an error');

    const body = await new Promise((done) => { canvas.toBlob(done, 'image/jpeg', 0.95); });
    await fetch(`/frame/${number}`, { method: 'POST', body });
  };
  return film.length;
};
