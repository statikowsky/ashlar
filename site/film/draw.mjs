// Draws the films of the homepage: `node site/film/draw.mjs [local] [like] [search]`.
// It needs Chrome, `ffmpeg` with x264 and SVT-AV1, and `cwebp`. All three films need
// about four minutes. `--test <folder>` only saves ten frames of each film there.

import { execFileSync, spawn } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import http from 'node:http';
import { tmpdir } from 'node:os';
import path from 'node:path';

const CHROME = process.env.CHROME ?? '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
const [WIDTH, HEIGHT, RATE, RAYS] = [1548, 1338, 24, 224];
const OUT = path.join(import.meta.dirname, '../public/films');

const words = process.argv.slice(2);
const test = words.includes('--test') ? words.splice(words.indexOf('--test'), 2)[1] : null;
const names = words.length ? words : ['local', 'like', 'search'];
if (test) mkdirSync(test, { recursive: true });
const work = mkdtempSync(path.join(tmpdir(), 'ashlar-film-'));

let keep = null; // gets each frame
const server = http.createServer((request, answer) => {
  if (request.method === 'POST') {
    const parts = [];
    request.on('data', (part) => parts.push(part));
    request.on('end', async () => {
      await keep(Buffer.concat(parts), Number(path.basename(request.url)));
      answer.end();
    });
    return;
  }
  try {
    const type = { '.html': 'text/html', '.js': 'text/javascript' }[path.extname(request.url)] ?? 'image/webp';
    const body = readFileSync(path.join(import.meta.dirname, path.normalize(request.url)));
    answer.writeHead(200, { 'Content-Type': type }).end(body);
  } catch {
    answer.writeHead(404).end();
  }
}).listen(0, '127.0.0.1');
await new Promise((done) => { server.on('listening', done); });

const chrome = spawn(CHROME, ['--headless=new', '--mute-audio', '--no-first-run', `--user-data-dir=${work}/chrome`, '--remote-debugging-port=0', 'about:blank'], { stdio: ['ignore', 'ignore', 'pipe'] });
process.on('exit', () => chrome.kill());
const port = await new Promise((done) => {
  let text = '';
  chrome.stderr.on('data', (part) => {
    text += part;
    const found = /ws:\/\/[^:]+:(\d+)/.exec(text);
    if (found) done(found[1]);
  });
});
const [tab] = (await (await fetch(`http://127.0.0.1:${port}/json`)).json()).filter(({ type }) => type === 'page');
const socket = new WebSocket(tab.webSocketDebuggerUrl);
await new Promise((done) => { socket.onopen = done; });
let last = 0;
const waiting = new Map();
socket.onmessage = ({ data }) => {
  const { id, result } = JSON.parse(data);
  waiting.get(id)?.(result);
  waiting.delete(id);
};
const send = (method, params) => new Promise((done) => {
  waiting.set(++last, done);
  socket.send(JSON.stringify({ id: last, method, params }));
});
const run = async (expression) => {
  const { result, exceptionDetails } = await send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
  if (exceptionDetails) throw Error(exceptionDetails.exception?.description ?? exceptionDetails.text);
  return result.value;
};

const COLORS = ['-colorspace', 'bt709', '-color_primaries', 'bt709', '-color_trc', 'iec61966-2-1', '-pix_fmt', 'yuv420p'];
// One key frame only: a second one shows as a small jump in a film that moves so little.
const H264 = ['-c:v', 'libx264', '-x264-params', 'keyint=9999:min-keyint=9999:scenecut=0:ipratio=1.1:pbratio=1.1', '-aq-mode', '3'];
const ffmpeg = (...more) => ['-loglevel', 'error', '-y', ...more];

for (const name of names) {
  await send('Page.navigate', { url: `http://127.0.0.1:${server.address().port}/film.html` });
  while (await run('document.readyState !== "complete" || !window.prepare')) await new Promise((done) => { setTimeout(done, 50); });
  const length = await run(`prepare('${name}', ${WIDTH}, ${HEIGHT}, ${RAYS})`);
  if (test) {
    keep = (frame, number) => writeFileSync(path.join(test, `${name}-${number}.jpg`), frame);
    for (let i = 0; i < 10; i += 1) await run(`frame(${(i * length) / 10}, ${i})`);
    continue;
  }

  const master = path.join(work, `${name}.mp4`);
  const film = spawn('ffmpeg', ffmpeg('-f', 'image2pipe', '-framerate', `${RATE}`, '-c:v', 'mjpeg', '-i', '-', '-vf', 'scale=in_range=full:out_range=tv:in_color_matrix=bt601:out_color_matrix=bt709,format=yuv420p', ...H264, '-crf', '8', ...COLORS, master), { stdio: ['pipe', 'inherit', 'inherit'] });
  keep = (frame, number) => {
    if (number === 0) writeFileSync(path.join(work, `${name}.jpg`), frame);
    return new Promise((done) => { film.stdin.write(frame, done); });
  };
  for (let i = 0; i < length * RATE; i += 1) await run(`frame(${i / RATE}, ${i})`);
  film.stdin.end();
  await new Promise((done) => { film.on('close', done); });

  const make = (end, ...how) => execFileSync('ffmpeg', ffmpeg('-i', master, ...how, ...COLORS, '-movflags', '+faststart', '-an', path.join(OUT, `${name}${end}.mp4`)), { stdio: ['ignore', 'inherit', 'ignore'] });
  make('-av1', '-c:v', 'libsvtav1', '-preset', '4', '-crf', '36', '-g', '9999');
  make('', ...H264, '-preset', 'slower', '-crf', '25');
  make('-small', '-vf', 'scale=774:-2:flags=lanczos', ...H264, '-preset', 'slower', '-crf', '25');
  execFileSync('cwebp', ['-quiet', '-q', '82', '-m', '6', '-sharp_yuv', '-metadata', 'none', path.join(work, `${name}.jpg`), '-o', path.join(OUT, `${name}.webp`)]);
  console.log(`${name}: ${length} seconds`);
}
chrome.kill();
await new Promise((done) => { setTimeout(done, 300); });
rmSync(work, { recursive: true, force: true, maxRetries: 5 });
process.exit(0);
