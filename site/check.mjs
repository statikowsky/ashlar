// The checks of the homepage, in a Chrome without a window: `node site/check.mjs`.
// It proves that the page loads only its own files, that the small app works,
// and that the films play and stop. `--shots <folder>` also saves pictures.

import { spawn } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { serve } from './serve.mjs';

const CHROME = process.env.CHROME ?? '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
const shots = process.argv.includes('--shots') ? process.argv[process.argv.indexOf('--shots') + 1] : null;
if (shots) mkdirSync(shots, { recursive: true });

const wait = (time) => new Promise((done) => setTimeout(done, time));
let failures = 0;
const check = (what, is) => {
  if (!is) failures += 1;
  console.log(is ? 'ok  ' : 'FAIL', what);
};

const server = await serve(0);
const HOME = `http://127.0.0.1:${server.address().port}/ashlar/`;

const profile = mkdtempSync(path.join(tmpdir(), 'ashlar-site-'));
const chrome = spawn(CHROME, ['--headless=new', '--mute-audio', '--no-first-run', '--hide-scrollbars', `--user-data-dir=${profile}`, '--remote-debugging-port=0', 'about:blank'], { stdio: ['ignore', 'ignore', 'pipe'] });
const quit = async (code) => {
  chrome.kill();
  await wait(300);
  rmSync(profile, { recursive: true, force: true, maxRetries: 5 });
  process.exit(code);
};
setTimeout(() => { console.log('FAIL the time is over'); quit(1); }, 90_000).unref();
const address = await new Promise((done) => {
  let text = '';
  chrome.stderr.on('data', (part) => {
    text += part;
    const found = /ws:\/\/[^\s]+/.exec(text);
    if (found) done(found[0]);
  });
});

const socket = new WebSocket(address);
await new Promise((done) => { socket.onopen = done; });
let last = 0;
const waiting = new Map();
const pages = new Map();
socket.onmessage = ({ data }) => {
  const { id, result, error, sessionId, method, params } = JSON.parse(data);
  if (id) {
    waiting.get(id)(error ? { error } : result);
    waiting.delete(id);
  } else pages.get(sessionId)?.hear(method, params);
};
const send = (method, params = {}, sessionId) => new Promise((done) => {
  waiting.set(++last, done);
  socket.send(JSON.stringify({ id: last, method, params, sessionId }));
});

/** Opens the page in its own tab. */
async function visit(width, height, { calm = false, file = '' } = {}) {
  const { browserContextId } = await send('Target.createBrowserContext');
  const { targetId } = await send('Target.createTarget', { url: 'about:blank', browserContextId, width, height });
  const { sessionId } = await send('Target.attachToTarget', { targetId, flatten: true });
  const page = { requests: [], errors: [], downloads: [] };
  page.hear = (method, params) => {
    if (method === 'Fetch.requestPaused') {
      // In place of GitHub: the test sends nothing there.
      page.downloads.push(params.request.url);
      const responseHeaders = [{ name: 'Content-Disposition', value: 'attachment; filename=Ashlar.zip' }, { name: 'Content-Type', value: 'application/zip' }];
      send('Fetch.fulfillRequest', { requestId: params.requestId, responseCode: 200, responseHeaders, body: 'AAAA' }, sessionId);
    } else if (method === 'Network.requestWillBeSent' && !params.request.url.startsWith('https://github.com/')) page.requests.push(params.request.url);
    if (method === 'Network.responseReceived' && params.response.status >= 400) page.errors.push(`${params.response.status} ${params.response.url}`);
    if (method === 'Runtime.exceptionThrown') page.errors.push(params.exceptionDetails.exception?.description ?? params.exceptionDetails.text);
    if (method === 'Log.entryAdded' && params.entry.level === 'error') page.errors.push(params.entry.text);
  };
  pages.set(sessionId, page);
  const to = (method, params) => send(method, params, sessionId);
  await Promise.all(['Page', 'Runtime', 'Network', 'Log'].map((name) => to(`${name}.enable`)));
  await to('Fetch.enable', { patterns: [{ urlPattern: 'https://*' }] });
  await send('Browser.setDownloadBehavior', { behavior: 'deny', browserContextId });
  await to('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 1, mobile: width < 700 });
  await to('Emulation.setFocusEmulationEnabled', { enabled: true });
  if (calm) await to('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-reduced-motion', value: 'reduce' }] });

  page.run = async (code) => {
    const { result, exceptionDetails } = await to('Runtime.evaluate', { expression: code, returnByValue: true, awaitPromise: true });
    if (exceptionDetails) throw Error(exceptionDetails.exception?.description);
    return result.value;
  };
  page.until = async (code, time = 8000) => {
    for (const end = Date.now() + time; Date.now() < end; await wait(50)) if (await page.run(code)) return true;
    return false;
  };
  page.mouse = (type, x, y, more = {}) => to('Input.dispatchMouseEvent', { type, x, y, button: type === 'mouseMoved' ? 'none' : 'left', clickCount: 1, ...more });
  /** Clicks the visible element with this name or text. */
  page.click = async (css, name = '') => {
    const at = await page.run(`(() => {
      const it = [...document.querySelectorAll(${JSON.stringify(css)})].find((it) => it.checkVisibility() && (it.ariaLabel || it.textContent).includes(${JSON.stringify(name)}));
      const { x, y, width, height } = it?.getBoundingClientRect() ?? {};
      return it && [x + width / 2, y + height / 2];
    })()`);
    if (!at) return check(`${css} ${name} is there`, false);
    for (const type of ['mouseMoved', 'mousePressed', 'mouseReleased']) await page.mouse(type, ...at);
  };
  page.key = async (key) => { for (const type of ['keyDown', 'keyUp']) await to('Input.dispatchKeyEvent', { type, key, code: key }); };
  page.type = (text) => to('Input.insertText', { text });
  page.shot = async (name, whole = false) => {
    if (!shots) return;
    if (whole) await to('Emulation.setDeviceMetricsOverride', { width, height: await page.run('document.documentElement.scrollHeight'), deviceScaleFactor: 1, mobile: false });
    if (whole) await wait(700);
    writeFileSync(path.join(shots, `${name}.png`), Buffer.from((await to('Page.captureScreenshot', { format: 'png' })).data, 'base64'));
  };
  await to('Page.navigate', { url: HOME + file });
  await page.until('document.readyState === "complete"');
  return page;
}

const isQuiet = (page, name) => {
  check(`${name}: only files of the page`, page.requests.length > 4 && page.requests.every((url) => url.startsWith(HOME) || url.startsWith('data:')));
  check(`${name}: no error${page.errors.length ? `: ${page.errors.join(' | ')}` : ''}`, !page.errors.length);
};
const FILMS = '[...document.querySelectorAll("video")].map((it) => it.paused ? "rests" : "plays").join()';
const BLOCKS = '[...document.querySelectorAll(".block")].filter((it) => it.checkVisibility()).length';

async function app() {
  const page = await visit(1440, 900);
  const has = (text) => page.until(`document.querySelector(".app").innerText.includes(${JSON.stringify(text)})`, 2000);
  const shows = (number) => page.until(`${BLOCKS} === ${number}`, 2000);
  check('the app starts', await page.until('document.querySelector(".app")?.checkVisibility()'));
  check('18 blocks', await shows(18));
  await page.shot('app');
  await page.click('.row', 'By the sea');
  check('By the sea: 5 blocks', await shows(5));
  await page.click('.row', 'Cut to fit');
  await page.click('.block', 'Blackthorn');
  check('a block opens', await has('2 of 18'));
  check('with its large image', await page.until('document.querySelector(".viewer > img").src.includes("large/thorn")'));
  await wait(300);
  await page.shot('app-open');
  for (let step = 0; step < 3; step += 1) await page.key('ArrowRight');
  check('the arrow keys go to a text', await has('5 of 18'));
  await page.key('Escape');
  check('Escape closes the block', await page.until('!document.querySelector(".viewer").checkVisibility()'));
  await page.click('.tool', 'Search');
  await page.type('birds');
  check('a search finds 2 blocks', await shows(2) && await has('2 blocks in'));
  await page.shot('app-search');
  await page.click('.hue', 'red');
  check('a color makes it 1 block', await shows(1));
  await page.key('Escape');
  const [x, y, width, height] = await page.run('(() => { const { x, y, width, height } = document.querySelector(".size").getBoundingClientRect(); return [x, y, width, height]; })()');
  const at = (share) => [x + width * share, y + height / 2];
  const cell = 'document.querySelector(".block").offsetWidth';
  const before = await page.run(cell);
  const thumb = 0.05 + 0.9 * await page.run('Number(document.querySelector(".size").value)');
  await page.mouse('mousePressed', ...at(thumb), { buttons: 1 });
  for (const share of [0.6, 0.4, 0.2]) await page.mouse('mouseMoved', ...at(share), { button: 'left', buttons: 1 });
  await page.mouse('mouseReleased', ...at(0.2));
  check('the slider makes the blocks smaller', await page.until(`${cell} < ${before} * 0.8`, 2000));
  await page.click('.row', 'Explore');
  check('Explore has all 22 blocks', await shows(22));
  await page.click('.block', 'Poster');
  await wait(300);
  await page.click('.also button', 'Quiet interfaces');
  check('"Also in" opens the other channel', await shows(3));
  await page.click('.tool', 'Hide');
  check('the sidebar goes away', await page.until('!document.querySelector(".side").checkVisibility()'));
  await page.click('.tool', 'Show');
  await page.click('.row', 'Cut to fit');
  isQuiet(page, 'app');
}

async function films() {
  const page = await visit(1440, 900);
  check('no film plays or loads at the top', await page.run(FILMS) === 'rests,rests,rests' && !page.requests.some((url) => url.endsWith('.mp4')));
  for (const [index, plays] of ['plays,rests,rests', 'rests,plays,rests', 'rests,rests,plays'].entries()) {
    await page.run(`document.querySelectorAll('.film')[${index}].scrollIntoView({ block: 'center' })`);
    check(`only film ${index + 1} plays`, await page.until(`${FILMS} === "${plays}"`) && await page.until(`document.querySelectorAll("video")[${index}].currentTime > 0.2`));
  }
  await page.click('.film-key', 'Pause');
  check('the key stops a film', await page.until(`${FILMS} === "rests,rests,rests" && document.querySelectorAll(".film-key")[2].title === "Play the movement"`));
  isQuiet(page, 'films');
}

async function calm() {
  const page = await visit(1440, 900, { calm: true });
  await page.run('document.querySelector(".film").scrollIntoView({ block: "center" })');
  await wait(1200);
  check('less movement: no film loads', await page.run(FILMS) === 'rests,rests,rests' && !page.requests.some((url) => url.endsWith('.mp4')));
  await page.run('document.querySelector(".film-key").click()');
  check('less movement: the key starts a film', await page.until(`${FILMS} === "plays,rests,rests"`));
  isQuiet(page, 'less movement');
}

async function sizes(width, height, file = '') {
  const page = await visit(width, height, { file });
  const name = `${file || 'page'} ${width}`;
  await page.run('(async () => { for (const it of document.querySelectorAll("section, footer")) { it.scrollIntoView(); await new Promise((done) => setTimeout(done, 250)); } scrollTo(0, 0); })()');
  check(`${name}: nothing is too wide`, await page.run('document.documentElement.scrollWidth <= innerWidth'));
  check(`${name}: all images are here`, await page.until('[...document.images].every((it) => !it.getAttribute("src") || (it.complete && it.naturalWidth))'));
  check(`${name}: the font is here`, await page.run('document.fonts.check("500 36px \'Host Grotesk\'")'));
  if (width < 640) check(`${name}: the app does not load`, !page.requests.some((url) => url.includes('/small/')));
  check(`${name}: no download without a click`, !page.downloads.length);
  isQuiet(page, name);
  await page.shot(name.replace(/\W+/g, '-'), true);
}

async function links() {
  const page = await visit(1440, 900);
  await page.click('.download');
  check('the button opens the page with the steps', await page.until('location.pathname.endsWith("/download.html") && document.querySelectorAll(".steps li").length === 5'));
  await wait(1000);
  const ZIP = 'https://github.com/statikowsky/ashlar/releases/latest/download/Ashlar.zip';
  check('and the download starts, one time', page.downloads.join() === ZIP);
  check('the page stays and says so', await page.run('document.querySelector("h1").textContent === "The download starts now." && location.hash === ""'));
  await page.shot('download-started');
  await page.run('location.reload()');
  await wait(1000);
  check('a reload does not start it again', page.downloads.length === 1 && await page.run('document.querySelector("h1").textContent.startsWith("Download Ashlar")'));
  await page.click('.download');
  await wait(300);
  check('the button there gives the same file', page.downloads.join() === `${ZIP},${ZIP}`);
  await page.run('scrollTo(0, document.documentElement.scrollHeight)');
  check('the button stays during the scroll', await page.until('scrollY > 300 && document.querySelector(".download").getBoundingClientRect().top > 0', 2000));
  await page.click('.home');
  check('and a way back', await page.until('location.pathname.endsWith("/ashlar/") && document.querySelector(".promises")'));
  isQuiet(page, 'links');
}

await Promise.all([app(), films(), calm(), links()]);
const SIZES = [[390, 844], [1024, 768], [1440, 900], [1920, 1000]];
await Promise.all(SIZES.map((size) => sizes(...size)));
await Promise.all(SIZES.map((size) => sizes(...size, 'download.html')));
console.log(failures ? `${failures} checks failed` : 'All checks passed');
await quit(failures ? 1 : 0);
