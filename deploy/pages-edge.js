// Only bind to pvesail.margrop.net/* . GitHub Pages publishes this project
// at /PVESail/ under the account's existing Pages domain.
const files = new Set(['/', '/index.html', '/logo.svg', '/sailing.svg', '/app.js',
  '/style.css', '/install.sh', '/offline-install.sh', '/pvesail-linux-amd64',
  '/pvesail-linux-arm64', '/pvesail-offline.tar.gz', '/SHA256SUMS', '/revision.txt',
  '/latest.json']);
async function serve(request) {
  const url = new URL(request.url);
  if (url.hostname !== 'pvesail.margrop.net' || !files.has(url.pathname))
    return new Response('Not found', {status:404});
  if (url.protocol !== 'https:')
    return Response.redirect('https://pvesail.margrop.net' + url.pathname, 301);
  if (!['GET','HEAD'].includes(request.method))
    return new Response('Method not allowed', {status:405, headers:{Allow:'GET, HEAD'}});
  const path = url.pathname === '/' ? '/index.html' : url.pathname;
  const upstream = await fetch('https://blog.margrop.net/PVESail' + path, {
    method:request.method, redirect:'manual'
  });
  if (upstream.status !== 200)
    return new Response('Pages origin unavailable', {status:502});
  const headers = new Headers(upstream.headers);
  headers.set('Strict-Transport-Security','max-age=86400');
  headers.set('X-Content-Type-Options','nosniff');
  headers.set('Referrer-Policy','no-referrer');
  headers.set('Cache-Control','public, max-age=60');
  headers.delete('set-cookie');
  if (url.pathname.endsWith('.sh') || url.pathname === '/SHA256SUMS')
    headers.set('Content-Type','text/plain; charset=utf-8');
  return new Response(upstream.body,{headers});
}
addEventListener('fetch', event=>event.respondWith(serve(event.request)));
