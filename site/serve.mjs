// Shows the homepage on this computer: `node site/serve.mjs`, then open the address.

import { createReadStream, statSync } from 'node:fs';
import http from 'node:http';
import path from 'node:path';

const ROOT = path.join(import.meta.dirname, 'public');
const TYPES = { '.html': 'text/html', '.css': 'text/css', '.js': 'text/javascript', '.webp': 'image/webp', '.png': 'image/png', '.woff2': 'font/woff2', '.mp4': 'video/mp4' };

/** The page is in the folder `/ashlar/`, as on GitHub. Safari needs the parts of a video. */
export async function serve(port) {
  const server = http.createServer((request, answer) => {
    const name = decodeURIComponent(new URL(request.url, 'http://localhost').pathname).replace(/^\/ashlar\//, '');
    const file = path.join(ROOT, name || 'index.html');
    const size = file.startsWith(ROOT + path.sep) && statSync(file, { throwIfNoEntry: false })?.size;
    if (!size || !TYPES[path.extname(file)]) return answer.writeHead(404).end();
    const [, from, to] = /bytes=(\d+)-(\d*)/.exec(request.headers.range ?? '') ?? [];
    const [start, end] = [Number(from ?? 0), to ? Math.min(Number(to), size - 1) : size - 1];
    answer.writeHead(from ? 206 : 200, {
      'Content-Type': TYPES[path.extname(file)],
      'Content-Length': end - start + 1,
      'Accept-Ranges': 'bytes',
      ...(from && { 'Content-Range': `bytes ${start}-${end}/${size}` }),
    });
    createReadStream(file, { start, end }).on('error', () => answer.destroy()).pipe(answer);
  });
  server.listen(port, '127.0.0.1');
  await new Promise((done) => { server.on('listening', done); });
  return server;
}

if (import.meta.main) {
  const server = await serve(Number(process.argv[2] ?? 8000));
  console.log(`http://127.0.0.1:${server.address().port}/ashlar/`);
}
