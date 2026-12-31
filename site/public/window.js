// A small copy of Ashlar that works, with made-up blocks. It sends nothing.
// `state` has everything that can change, and `draw` shows it.

import { BLOCKS, CHANNELS } from './blocks.js';

const KINDS = ['All', 'Images', 'Texts'];
const HUES = { red: '#c94a3d', orange: '#e08a3c', yellow: '#e3c44e', green: '#5f9e5a', blue: '#5a87be', brown: '#8a6647', grey: '#a8a8ae' };
const ME = 'Emma Clark';

// All sizes are in points of the app, as in `style.css`.
const [SIDE, HEADER, FILTERS, FACTS, MARGIN, GAP] = [248, 48, 74, 280, 24, 20];
// The largest and the smallest block, as in the app.
const [LARGE, SMALL] = [600, 100];

const box = document.querySelector('.window');
const stage = box.parentElement;
const hint = document.querySelector('.hint');
const calm = matchMedia('(prefers-reduced-motion: reduce)');

const state = {
  channel: 'cut', wish: 230, turned: false, top: 0,
  side: true, facts: true, open: null, full: false,
  finding: false, words: '', kind: null, hue: null,
  glides: false, grows: false, slide: null,
  wide: 1280, tall: 841,
};
let app = null; // the parts of the app, when it is there
let unit = 1; // the size of one point on the screen
let touched = false;

const u = (points) => `calc(${Math.round(points * 100) / 100} * var(--u))`;
const small = (block) => `images/small/${block.id}.webp`;
const large = (block) => `images/large/${block.id}.webp`;
const change = (news) => { Object.assign(state, news); draw(); };

// What the app shows

function blocks() {
  if (state.finding) {
    const words = state.words.toLowerCase().split(/\s+/).filter(Boolean);
    return BLOCKS.filter((block) => {
      const text = `${block.name} ${block.text ?? ''} ${block.about}`.toLowerCase();
      const fits = !state.kind || state.kind === (block.text ? 'Texts' : 'Images');
      return fits && (!state.hue || block.hues.includes(state.hue)) && words.every((word) => text.includes(word));
    });
  }
  const has = state.channel === 'explore'
    ? BLOCKS.map((_, index) => BLOCKS[(index * 9 + 14) % BLOCKS.length])
    : CHANNELS.find(({ id }) => id === state.channel).has.map((id) => BLOCKS.find((block) => block.id === id));
  return state.turned ? [...has].reverse() : has;
}

const home = (block) => CHANNELS.find(({ has }) => has.includes(block.id));
const left = () => (state.side ? SIDE : 0);
const above = () => HEADER + (state.finding ? FILTERS : 0);

function grid() {
  const width = state.wide - left() - 2 * MARGIN + GAP;
  const least = Math.max(1, Math.ceil(width / (LARGE + GAP)));
  const most = Math.max(least, Math.floor(width / (SMALL + GAP)));
  const columns = Math.min(most, Math.max(least, Math.round(width / (state.wish + GAP))));
  const cell = width / columns - GAP;
  return { width, least, most, columns, cell, row: cell + (state.finding ? 52 : 32) + GAP };
}

/** The place of a block in the grid, and of its image in the block. */
function place(block, index) {
  const { columns, cell, row } = grid();
  const aspect = block.text ? 1 : block.w / block.h;
  const [w, h] = aspect >= 1 ? [cell, cell / aspect] : [cell * aspect, cell];
  return { x: MARGIN + (index % columns) * (cell + GAP), y: Math.floor(index / columns) * row, px: (cell - w) / 2, py: (cell - h) / 2, w, h, cell };
}

/** The place of the image of the open block. */
function openPlace(block, index) {
  if (!state.full) {
    const at = place(block, index);
    return { x: left() + at.x + at.px, y: above() + at.y + at.py - state.top, w: at.w, h: at.h };
  }
  const [wide, tall] = [state.wide - (state.facts ? FACTS : 0), state.tall - HEADER];
  const scale = Math.min((wide - 48) / block.w, (tall - 48) / block.h);
  const [w, h] = [block.w * scale, block.h * scale];
  return { x: (wide - w) / 2, y: HEADER + (tall - h) / 2, w, h };
}

// What the visitor does

function go(channel) {
  change({ channel, open: null, full: false, finding: false, turned: false, glides: false, top: 0 });
  app.list.scrollTop = 0;
}

function find() {
  app.field.value = '';
  change({ finding: true, words: '', kind: null, hue: null, glides: false, top: 0 });
  app.list.scrollTop = 0;
  app.field.focus({ preventScroll: true });
}

function leave() {
  change({ finding: false, glides: false, top: 0 });
  app.root.focus({ preventScroll: true });
}

function open(block) {
  app.root.focus({ preventScroll: true });
  if (calm.matches) return change({ open: block.id, full: true, grows: false });
  change({ open: block.id, full: false, grows: true });
  // The first frame has the image at its place in the grid.
  requestAnimationFrame(() => requestAnimationFrame(() => { if (state.open === block.id) change({ full: true }); }));
}

function shut() {
  const end = () => {
    const cell = app.cells.get(state.open);
    change({ open: null, full: false });
    cell?.focus({ preventScroll: true });
  };
  if (calm.matches) return end();
  change({ full: false, grows: true });
  setTimeout(() => { if (state.open && !state.full) end(); }, 230);
}

function step(by) {
  const all = blocks();
  const next = all[all.findIndex(({ id }) => id === state.open) + by];
  if (next) change({ open: next.id, grows: false });
}

function press(event) {
  const work = state.open
    ? { ArrowLeft: () => step(-1), ArrowRight: () => step(1), Escape: shut }[event.key]
    : state.finding && event.key === 'Escape' && leave;
  if (!work) return;
  event.preventDefault();
  work();
}

function resize() {
  const { least, most, width } = grid();
  const slide = Number(app.size.value);
  change({ slide, wish: width / Math.round(most - slide * (most - least)) - GAP, glides: true });
}

function touch() {
  touched = true;
  hint.classList.remove('on');
}

// The parts of the app

const SIGNS = {
  side: '<path d="M1.5 3h13v10h-13zM6.5 3v10"/><path class="thin" d="M3 5.5h2M3 7.5h2M3 9.5h2"/>',
  facts: '<path d="M1.5 3h13v10h-13zM9.5 3v10"/>',
  plus: '<path d="M8 2.5v11M2.5 8h11"/>',
  order: '<path d="M5 13.5v-11M2 5.5l3-3 3 3M11 2.5v11M8 10.5l3 3 3-3"/>',
  find: '<circle cx="7" cy="7" r="4.5"/><path d="M10.2 10.2l4 4"/>',
  keys: '<path d="M6 6V4.25A1.75 1.75 0 1 0 4.25 6h7.5A1.75 1.75 0 1 0 10 4.25v7.5A1.75 1.75 0 1 0 11.75 10h-7.5A1.75 1.75 0 1 0 6 11.75z"/>',
  filter: '<path d="M1.5 4h13M4 8h8M6.5 12h3"/>',
  feed: '<rect x="2" y="2.5" width="4.5" height="4.5"/><rect x="2" y="9" width="4.5" height="4.5"/><path d="M9 4.75h5M9 11.25h5"/>',
  explore: '<circle cx="8" cy="8" r="6"/><path d="M10.8 5.2L9.2 9.2 5.2 10.8 6.8 6.8z"/>',
  bell: '<path d="M2.5 11.5h11M4 11.5v-4.5a4 4 0 0 1 8 0v4.5M6.5 13.75h3"/>',
  down: '<path d="M4 6l4 4 4-4"/>',
  right: '<path d="M6 4l4 4-4 4"/>',
};
const sign = (name, size = '') => `<svg class="sign ${size}" viewBox="0 0 16 16" aria-hidden="true">${SIGNS[name]}</svg>`;
const tool = (name, label, inside) => `<button type="button" class="tool ${name}" aria-label="${label}" title="${label}">${inside}</button>`;

const APP = `
<div class="app" tabindex="0" role="application" aria-label="A small copy of Ashlar that works">
  <div class="under">
    <div class="side">
      <div class="tools">${tool('hide-side', 'Hide the sidebar', sign('side'))}<span class="tool">${sign('plus')}</span><span class="tool">${sign('order')}</span>${tool('search', 'Search', sign('find'))}<span class="tool">${sign('keys')}</span></div>
      <div class="places">
        <div class="row">${sign('feed', 's14')}Feed</div>
        <button type="button" class="row explore">${sign('explore', 's14')}Explore</button>
        <div class="row">${sign('bell', 's14')}Notifications</div>
      </div>
      <div class="mine"></div>
      <div class="row following">${sign('down', 's13')}<span class="label">Following</span><span>${CHANNELS.filter(({ owner }) => owner).length}</span></div>
      <div class="theirs"></div>
      <div class="me">${ME}</div>
    </div>
    <div class="bar">
      ${tool('show-side', 'Show the sidebar', sign('side'))}
      <div class="browse">
        <span class="owner"></span><span class="here"></span><span class="space"></span><span class="total"></span>
        ${tool('filter', 'Find a block', sign('filter'))}${tool('turn', 'Turn the order around', sign('order'))}
        <svg class="few" viewBox="0 0 7 7" aria-hidden="true"><path d="M.5 .5h6v6h-6z"/></svg>
        <input class="size" type="range" min="0" max="1" step="any" aria-label="Size of the blocks">
        <svg class="many" viewBox="0 0 12 12" aria-hidden="true"><path d="M.5 .5h11v11h-11z"/></svg>
      </div>
      <div class="find">
        <label>${sign('find', 's14')}<input type="text" aria-label="Search" autocomplete="off" spellcheck="false" placeholder="Try birds, 1748 or blue ferns"></label>
        <button type="button" class="leave">Close <span>Esc</span></button>
      </div>
    </div>
    <div class="filters"><div class="choices"></div><div class="found" role="status"></div></div>
    <div class="list"><div class="sheet"></div></div>
    <div class="thumb"></div>
  </div>
  <div class="viewer">
    <div class="fade">
      <div class="head"><button type="button" class="back"></button><span class="middle"><b></b><span></span></span>${tool('prior', 'Previous', '←')}${tool('next', 'Next', '→')}${tool('about', 'Information', sign('facts'))}${tool('close', 'Close', '×')}</div>
      <div class="facts">
        <div class="big"></div>
        <dl></dl>
        <div class="actions"><span>Connect…<i>K</i></span><span>Edit…<i>E</i></span><span>Open on Are.na</span></div>
        <div class="more">${sign('right', 's12')}Comments</div>
        <div class="also"><p>Also in</p><div></div></div>
      </div>
      <div class="reading"><p></p></div>
    </div>
    <img alt="" draggable="false">
  </div>
</div>`;

const make = (html) => {
  const template = document.createElement('template');
  template.innerHTML = html.trim();
  return template.content.firstElementChild;
};
const mark = (color) => {
  const it = make('<span class="mark"></span>');
  it.style.background = color;
  return it;
};
const text = (kind, words) => {
  const it = make(`<span class="${kind}"></span>`);
  it.textContent = words;
  return it;
};
const button = (kind, ...inside) => {
  const it = make(`<button type="button" class="${kind}"></button>`);
  it.append(...inside);
  return it;
};

function build() {
  const root = make(APP);
  const $ = (name) => root.querySelector(name);
  const on = (name, work) => $(name).addEventListener('click', work);
  app = {
    root, under: $('.under'), side: $('.side'), show: $('.show-side'), explore: $('.explore'),
    browse: $('.browse'), owner: $('.owner'), here: $('.here'), total: $('.total'), size: $('.size'),
    find: $('.find'), field: $('.find input'), filters: $('.filters'), found: $('.found'),
    list: $('.list'), sheet: $('.sheet'), thumb: $('.thumb'),
    viewer: $('.viewer'), image: $('.viewer > img'), back: $('.back'), name: $('.middle b'), number: $('.middle span'),
    about: $('.about'), facts: $('.facts'), big: $('.big'), list2: $('dl'), also: $('.also'), channels: $('.also div'), reading: $('.reading'),
    rows: new Map(), cells: new Map(), kinds: new Map(), hues: new Map(),
  };

  for (const channel of CHANNELS) {
    const row = button('row', mark(channel.mark), text('label', channel.name), text('count', channel.has.length));
    row.addEventListener('click', () => go(channel.id));
    app.rows.set(channel.id, row);
    $(channel.owner ? '.theirs' : '.mine').append(row);
  }
  for (const name of KINDS) {
    const kind = button('kind', name);
    kind.addEventListener('click', () => change({ kind: name === 'All' ? null : name, glides: false }));
    app.kinds.set(name, kind);
  }
  for (const [name, color] of Object.entries(HUES)) {
    const hue = button('hue', make('<span></span>'));
    hue.ariaLabel = name;
    hue.firstChild.style.background = color;
    hue.addEventListener('click', () => change({ hue: state.hue === name ? null : name, glides: false }));
    app.hues.set(name, hue);
  }
  $('.choices').append(...app.kinds.values(), make('<span class="space"></span>'), ...app.hues.values());
  // Each block keeps its own element, so that it can glide to its new place.
  for (const block of BLOCKS) {
    const inside = block.text ? text('text', block.text) : make('<img alt="" draggable="false">');
    if (!block.text) inside.src = small(block);
    const where = text('home', home(block).name);
    where.prepend(mark(home(block).mark));
    const label = make('<span class="label"></span>');
    label.append(text('title-line', block.name), where);
    const cell = button('block', inside, label);
    cell.ariaLabel = block.name;
    cell.addEventListener('click', () => open(block));
    app.cells.set(block.id, cell);
  }
  app.sheet.append(...app.cells.values());

  on('.hide-side', () => change({ side: false, glides: true }));
  on('.show-side', () => change({ side: true, glides: true }));
  on('.search', find);
  on('.filter', find);
  on('.leave', leave);
  on('.explore', () => go('explore'));
  on('.turn', () => change({ turned: !state.turned, glides: true }));
  on('.prior', () => step(-1));
  on('.next', () => step(1));
  on('.about', () => change({ facts: !state.facts, grows: true }));
  on('.back', shut);
  on('.close', shut);
  app.field.addEventListener('input', () => change({ words: app.field.value, glides: false, top: 0 }));
  app.size.addEventListener('input', () => { touch(); resize(); });
  for (const end of ['pointerup', 'keyup']) app.size.addEventListener(end, () => change({ slide: null }));
  app.list.addEventListener('scroll', () => change({ top: app.list.scrollTop / unit }));
  root.addEventListener('keydown', press);
  root.addEventListener('pointerdown', touch);
  root.addEventListener('wheel', touch, { passive: true });
}

// The picture of the app

const put = (it, at) => Object.assign(it.style, { left: u(at.x), top: u(at.y), width: u(at.w), height: u(at.h) });

function draw() {
  if (!app) return;
  const [all, { columns, least, most, row }] = [blocks(), grid()];
  const channel = CHANNELS.find(({ id }) => id === state.channel);
  const { root } = app;
  root.classList.toggle('folded', !state.side);
  root.classList.toggle('finding', state.finding);
  root.classList.toggle('glides', state.glides);
  root.classList.toggle('grows', state.grows);
  root.classList.toggle('full', state.full);
  root.classList.toggle('with-facts', state.facts);
  root.style.setProperty('--left', u(left()));
  root.style.setProperty('--above', u(above()));

  app.side.hidden = !state.side;
  app.show.hidden = state.side;
  for (const [id, it] of app.rows) it.setAttribute('aria-current', id === state.channel && !state.finding);
  app.explore.setAttribute('aria-current', state.channel === 'explore' && !state.finding);

  app.browse.hidden = state.finding;
  app.owner.textContent = channel ? channel.owner ?? ME : 'Are.na';
  app.here.textContent = channel?.name ?? 'Explore';
  app.total.textContent = channel ? `${all.length} items` : '';
  app.size.value = state.slide ?? (most - columns) / Math.max(1, most - least);

  app.find.hidden = app.filters.hidden = !state.finding;
  for (const [name, it] of app.kinds) it.setAttribute('aria-pressed', (state.kind ?? 'All') === name);
  for (const [name, it] of app.hues) it.setAttribute('aria-pressed', state.hue === name);
  const homes = new Set(all.map(home)).size;
  const count = (number, name) => `${number} ${name}${number === 1 ? '' : 's'}`;
  app.found.textContent = all.length ? `${count(all.length, 'block')} in ${count(homes, 'channel')}` : 'Nothing found. Try sea, birds or type.';

  for (const block of BLOCKS) {
    const [it, index] = [app.cells.get(block.id), all.indexOf(block)];
    it.hidden = index < 0;
    if (index < 0) continue;
    const at = place(block, index);
    put(it, { x: at.x, y: at.y, w: at.cell, h: at.cell });
    if (!block.text) put(it.firstChild, { x: at.px, y: at.py, w: at.w, h: at.h });
  }
  const [tall, space] = [Math.ceil(all.length / columns) * row, state.tall - above()];
  app.sheet.style.height = u(tall);
  app.thumb.hidden = tall <= space;
  app.thumb.style.top = u(above() + 1 + (state.top / tall) * space);
  app.thumb.style.height = u((space * space) / tall);

  drawOpen(all, channel);
}

function drawOpen(all, channel) {
  const index = all.findIndex(({ id }) => id === state.open);
  const block = all[index];
  app.viewer.hidden = !block;
  app.under.inert = Boolean(block);
  if (!block) return;
  app.back.textContent = `←  ${state.finding ? 'Search' : channel?.name ?? 'Explore'}`;
  app.name.textContent = app.big.textContent = block.name;
  app.number.textContent = `${index + 1} of ${all.length}`;
  app.about.setAttribute('aria-pressed', state.facts);
  app.facts.hidden = !state.facts;
  app.reading.hidden = !block.text;
  app.reading.firstElementChild.textContent = block.text ?? '';
  app.image.hidden = Boolean(block.text);
  if (!block.text) put(app.image, openPlace(block, index));
  if (app.shown === block.id) return;

  app.shown = block.id;
  const facts = [
    ['Type', block.text ? 'Text' : `Image, ${block.w} × ${block.h}`],
    ...(block.file ? [['Format', block.file]] : []),
    ['Added by', channel?.owner ?? ME],
    ['Added', block.day],
  ];
  app.list2.replaceChildren(...facts.flatMap((pair) => pair.map((words, side) => {
    const it = document.createElement(side ? 'dd' : 'dt');
    it.textContent = words;
    return it;
  })));
  const others = CHANNELS.filter((other) => other !== channel && other.has.includes(block.id));
  app.also.hidden = !others.length;
  app.channels.replaceChildren(...others.map((other) => {
    const it = button('', mark(other.mark), other.name);
    it.addEventListener('click', () => go(other.id));
    return it;
  }));
  if (block.text) return;
  // The small image is here already, and the large one takes its place later.
  app.image.src = small(block);
  app.image.alt = block.name;
  const image = new Image();
  image.src = large(block);
  image.decode().then(() => { if (app.shown === block.id) app.image.src = image.src; }).catch(() => {});
}

// The app follows its place on the page. A small place has only the picture.

let starts = false;
function measure() {
  unit = parseFloat(getComputedStyle(box).fontSize) / 10;
  const [wide, tall] = [box.offsetWidth / unit, box.offsetHeight / unit];
  const fits = stage.offsetWidth >= 640 && stage.offsetHeight >= 560;
  if (fits && !starts) start();
  if (app) app.root.hidden = !fits;
  if (!fits) hint.classList.remove('on');
  else if (app?.root.isConnected && !touched) hint.classList.add('on');
  change({ wide, tall, glides: false });
}

/** Puts the app in front of the picture when its images are here. */
async function start() {
  starts = true;
  build();
  await Promise.allSettled([...app.sheet.querySelectorAll('img')].map((image) => image.decode()));
  box.querySelector('.still').after(app.root);
  measure();
  // One small movement shows that the window is alive.
  for (const [time, wish] of [[1500, 150], [2900, 230]]) {
    setTimeout(() => { if (!touched && !calm.matches) change({ wish, glides: true }); }, time);
  }
}

new ResizeObserver(measure).observe(box);
measure();
