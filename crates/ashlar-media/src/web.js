// Runs in the web view, apart from the scripts of the page: it tells the app
// what the video does, and does what the app wants.
(() => {
  const video = () => document.querySelector("video");
  let last = "";
  let muted = MUTED;
  const tell = () => {
    const v = video();
    if (!v) return;
    const news = [
      v.currentTime, v.duration, v.videoWidth, v.videoHeight,
      +!v.paused, +(v.readyState < 3), +v.ended, v.error ? v.error.code : 0,
    ].join(" ");
    if (news !== last) webkit.messageHandlers.ashlar.postMessage((last = news));
  };
  globalThis.ashlar = {
    play: () => video()?.play().catch(() => {}),
    pause: () => video()?.pause(),
    seek: (time) => { const v = video(); if (v) v.currentTime = time; tell(); },
    mute: (value) => { muted = value; const v = video(); if (v) v.muted = value; },
  };
  // The page of a file has only the video; the app has the controls.
  const isFile = PAGE_IS_FILE;
  const dress = () => {
    const style = document.createElement("style");
    style.textContent = "html,body{background:#000!important}" + (isFile
      ? "video{position:fixed;inset:0;width:100%;height:100%;margin:0;max-width:none;max-height:none}" : "");
    document.documentElement.append(style);
    if (isFile && video()) video().controls = false;
  };
  addEventListener("DOMContentLoaded", dress);
  // Before the first sound. A page can load more than one video.
  addEventListener("loadstart", (event) => { if (muted) event.target.muted = true; }, true);
  for (const name of ["play", "pause", "seeked", "ended", "loadedmetadata", "playing", "waiting", "error"])
    addEventListener(name, tell, true);
  setInterval(tell, 100);
})();
