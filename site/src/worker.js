// Pages answers a request for a part of a file with the whole file, and Safari does not play a film then. This runs for the films only (see _routes.json).
const SIZE = {{SIZES}};
export default {
  async fetch(request, env, ctx) {
    const url = new URL(request.url), size = SIZE[url.pathname]; if (!size || !['GET', 'HEAD'].includes(request.method)) return env.ASSETS.fetch(request);
    const head = { 'content-type': 'video/mp4', 'accept-ranges': 'bytes', 'cache-control': 'public, max-age=86400, stale-while-revalidate=604800', 'x-content-type-options': 'nosniff', 'access-control-allow-origin': '*' };
    const m = /^bytes=(\d*)-(\d*)$/.exec(request.headers.get('range') || ''), some = m && (m[1] || m[2]);
    let from = 0, to = size - 1; if (some) { if (m[1]) { from = +m[1]; if (m[2]) to = Math.min(to, +m[2]); } else from = Math.max(0, size - +m[2]); }
    if (from > to) return new Response(null, { status: 416, headers: { ...head, 'content-range': `bytes */${size}` } });
    const answer = body => new Response(body, { status: some ? 206 : 200, headers: { ...head, 'content-length': String(to - from + 1), ...(some ? { 'content-range': `bytes ${from}-${to}/${size}` } : {}) } });
    if (request.method === 'HEAD') return answer(null);
    const plain = new Request(url.origin + url.pathname), key = new Request(`${url.origin}${url.pathname}?${size}`), cache = caches.default;
    // the edge cache cuts parts by itself, so the second viewer near the same place gets them from there
    if (some) { const hit = await cache.match(new Request(key, { headers: { range: `bytes=${from}-${to}` } })); if (hit && hit.status === 206) return answer(hit.body); ctx.waitUntil(env.ASSETS.fetch(plain).then(r => r.ok && cache.put(key, new Response(r.body, { headers: { ...head, 'content-length': String(size) } }))).catch(() => {})); }
    const full = await env.ASSETS.fetch(plain); if (!full.ok) return full; if (from === 0 && to === size - 1) return answer(full.body);
    const { readable, writable } = new FixedLengthStream(to - from + 1);
    ctx.waitUntil((async () => {
      const r = full.body.getReader(), w = writable.getWriter(); let at = 0;
      try { while (at <= to) { const { done, value } = await r.read(); if (done) break; const a = Math.max(0, from - at), b = Math.min(value.length, to + 1 - at); if (b > a) await w.write(value.subarray(a, b)); at += value.length; } await w.close(); } catch (e) { await w.abort(e).catch(() => {}); } finally { r.cancel().catch(() => {}); }
    })());
    return answer(readable);
  }
};
