// The buttons on the homepage open this page with `#start`: then the download starts
// by itself. Without this script, or on another computer than a Mac, the button does it.

const link = document.querySelector('.download');
const isMac = /^Mac/.test(navigator.platform) && !navigator.maxTouchPoints; // an iPad says that it is a Mac

if (location.hash === '#start') {
  // A reload must not start a second download.
  history.replaceState(null, '', location.pathname);
  if (isMac) {
    document.querySelector('h1').textContent = 'The download starts now.';
    link.textContent = 'Download again';
    // The answer is a file, so this page stays.
    const start = () => { location.href = link.href; };
    if (document.readyState === 'complete') start();
    else addEventListener('load', start, { once: true });
  }
}
