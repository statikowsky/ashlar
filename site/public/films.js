// The three films. Each one plays only while the visitor sees it, and has a key
// to stop it. Nothing moves, and nothing loads, for a person who asks for less
// movement or less data, until that person presses the key.

const KEYS = {
  pause: '<path d="M3 1.5h2.8v11H3zM8.2 1.5H11v11H8.2z"/>',
  play: '<path d="M3 1.2l9 5.8-9 5.8z"/>',
};
const isCalm = matchMedia('(prefers-reduced-motion: reduce)').matches || Boolean(navigator.connection?.saveData);
const films = new Map();

const eye = new IntersectionObserver((entries) => {
  for (const { target, isIntersecting } of entries) films.get(target)(isIntersecting);
}, { threshold: 0.2 });

for (const film of document.querySelectorAll('.film')) {
  const video = film.querySelector('video');
  let [isSeen, rests] = [false, isCalm];
  const roll = () => {
    if (isSeen && !rests) video.play().catch(() => {});
    else video.pause();
  };

  const key = document.createElement('button');
  key.type = 'button';
  key.className = 'film-key';
  const show = () => {
    const name = video.paused ? 'play' : 'pause';
    key.innerHTML = `<svg viewBox="0 0 14 14" aria-hidden="true">${KEYS[name]}</svg>`;
    key.title = video.paused ? 'Play the movement' : 'Pause the movement';
    key.setAttribute('aria-label', key.title);
  };
  key.addEventListener('click', () => {
    rests = !video.paused;
    roll();
  });
  video.addEventListener('play', show);
  video.addEventListener('pause', show);
  video.muted = true;
  show();
  film.append(key);

  films.set(film, (seen) => {
    isSeen = seen;
    roll();
  });
  eye.observe(film);
}
