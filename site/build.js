// node build.js   writes every page, its markdown twin, llms.txt, sitemap and the rest into dist/ (text only; films, pictures and icons come from static/, see README.md)
const fs = require('fs'), path = require('path'), S = __dirname + '/src/', O = __dirname + '/dist/';
const SITE = process.env.SITE || 'https://kilnfilm.pages.dev', GH = 'https://github.com/conceptmates/kiln-3d', DATE = '2026-12-29', DATE_LONG = '29 December 2026';
const KEY = process.env.INDEXNOW_KEY || (fs.existsSync(__dirname + '/.indexnow') ? fs.readFileSync(__dirname + '/.indexnow', 'utf8').trim() : '');   // search engines are told about new pages with it. It stays out of the repository
const read = f => fs.readFileSync(S + f, 'utf8'), out = (f, t) => { fs.mkdirSync(path.dirname(O + f), { recursive: true }); fs.writeFileSync(O + f, t); };
const esc = t => t.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;'), plain = h => h.replace(/<[^>]+>/g, '').replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&amp;/g, '&').replace(/\s+/g, ' ').trim();
const logo = JSON.parse(fs.readFileSync(__dirname + '/logo/logo.json')), faq = require('./src/faq.js'), vaseText = fs.readFileSync(__dirname + '/scenes/vase.kiln', 'utf8').trim();
const lines = vaseText.split('\n').length;
const vase = esc(vaseText).replace(/frame(?:\/71|\*1\.8)?/g, m => m.length > 5 ? `<mark>${m}</mark>` : m);
/* one example for the guide, the skill and llms.txt */
const EX = { shot1: read('shot1.kiln').trim(), parts: read('parts.sh').trim(), shot2: read('shot2.sh').trim(), edit: read('edit.kiln').trim() };
const text = t => t.replaceAll('{{SITE}}', SITE).replaceAll('{{DATE}}', DATE).replace('{{SHOT1}}', () => EX.shot1).replace('{{PARTS}}', () => EX.parts).replace('{{SHOT2}}', () => EX.shot2).replace('{{EDIT}}', () => EX.edit)
  .replace('{{DEMO}}', () => EX.shot1.replace('scene shot1', 'scene demo').replace('mode=pt', 'mode=fast')).replace('{{DEMO_PARTS}}', () => EX.parts.replaceAll('shot1.kiln', 'demo.kiln'));
const fill = t => t.replace('{{VASE}}', () => vase).replace('{{CONNECT}}', () => read('connect.html').trim()).replace('{{FAQ}}', () => faq.map(([q, a]) => `<dt>${q}</dt>\n<dd>${a.map(p => `<p>${p}</p>`).join('')}</dd>`).join('\n'))
  .replace('{{SHOT1}}', () => esc(EX.shot1)).replace('{{PARTS}}', () => esc(EX.parts)).replace('{{SHOT2}}', () => esc(EX.shot2)).replace('{{EDIT}}', () => esc(EX.edit)).replaceAll('{{DATE_LONG}}', DATE_LONG).replaceAll('{{SITE}}', SITE).replaceAll('{{LINES}}', lines);

const PAGES = [
  { url: '/', src: 'home.html', js: true, title: 'Kiln: open-source 3D and video studio for AI agents', desc: 'Claude Code, Codex, Cursor and other AI agents use Kiln to make 3D pictures, films and game models from a text file. Free, open source, runs on your own computer.' },
  { url: '/make-a-video-with-ai/', src: 'guide.html', name: 'Make a video with an AI agent', title: 'Make a video with an AI agent, free and open source | Kiln', desc: 'Step by step from an idea to an MP4 with Claude Code, Codex or Cursor. Install, scene, preview, render, titles and music, with tested commands.' },
  { url: '/mcp/', src: 'mcp.html', name: 'Connect an agent', title: '3D MCP server for Claude Code, Codex and Cursor | Kiln', desc: 'One line gives your agent six tools to build 3D scenes, measure them and render pictures and films on your own computer. Free and open source.' },
  { url: '/kiln-vs-blender/', src: 'compare.html', name: 'Kiln or Blender', title: 'Kiln or Blender for AI agents: speed, tokens and limits', desc: 'The same room took 41.5 seconds in Blender Cycles and 10.45 in Kiln. Where Kiln is better for AI agents, where Blender is better, and how we measured.' },
];

const mark = c => `<svg viewBox="28 30.5 200 201.5" class="${c}" aria-hidden="true"><path d="${logo.mark}"/></svg>`;
const nav = at => { const l = (u, t, c = '') => `<a href="${u}"${u === at ? ' aria-current="page"' : ''}${c ? ` class="${c}"` : ''}>${t}</a>`; return `<a class="skip" href="#main">Skip to the text</a>
<header class="nav"><a class="nav-k" href="/" aria-label="Kiln, front page">${mark('k')}</a><nav aria-label="Main">${l('/make-a-video-with-ai/', 'Make a video')}${l('/mcp/', 'Connect an agent', 'opt')}${l('/kiln-vs-blender/', 'Kiln or Blender', 'opt')}${l(GH, 'GitHub')}</nav></header>`; };
const foot = `<footer>
<div class="foot">
<ul><li><a href="/make-a-video-with-ai/">Make a video with an agent</a></li><li><a href="/mcp/">Connect an agent</a></li><li><a href="/kiln-vs-blender/">Kiln or Blender</a></li><li><a href="/llms.txt">Text for AI agents</a></li></ul>
<ul><li><a href="${GH}">Code on GitHub</a></li><li><a href="${GH}/blob/main/docs/START.md">Quick start</a></li><li><a href="${GH}/blob/main/docs/INDEX.md">All documentation</a></li><li><a href="${GH}/blob/main/docs/FEATURES.md">Features and limits</a></li></ul>
<div class="credits"><p>The mole film is our remake of a short film by <a href="https://x.com/rezaistudio/status/2123758967109362147">Kaveh R (@rezaistudio)</a>. The Tokyo film follows shots by <a href="https://www.youtube.com/watch?v=AcTym3OESBI">Around The World 4K</a>. No picture and no sound of either is in ours.</p>
<p>Cat body: “Sphynx Cat - Rigged &amp; Animated” by Animal Animator, <a href="https://creativecommons.org/licenses/by/4.0/">CC BY 4.0</a>, changed. Head scan: Lee Perry-Smith, <a href="https://creativecommons.org/licenses/by/3.0/">CC BY 3.0</a>, changed. Many textures and models: Poly Haven, CC0. <a href="${GH}/blob/main/docs/CREDITS.md">All credits</a></p></div>
</div>
<div class="word"><svg viewBox="0 0 ${logo.w} ${logo.h}" role="img" aria-label="Kiln"><path fill="currentColor" d="${logo.letters}"/><circle class="dot" cx="${logo.dot[0]}" cy="${logo.dot[1]}" r="${logo.dr}"/></svg></div>
<div class="legal"><span>Free software, GPL-3.0-or-later</span><span>Kiln is alpha</span></div>
</footer>`;

/* data for search engines: only what the page says */
const org = { '@type': 'Organization', '@id': SITE + '/#org', name: 'Conceptmates', url: 'https://github.com/conceptmates' };
const app = { '@type': 'SoftwareApplication', '@id': SITE + '/#kiln', name: 'Kiln', alternateName: ['Kiln Film', 'Kiln 3D', 'kiln-3d'], url: SITE + '/', description: 'Kiln is a free, open-source 3D program that AI agents use through text. An agent writes a scene file, checks it, and renders it to a PNG picture or an MP4 film.', applicationCategory: 'MultimediaApplication', applicationSubCategory: '3D animation and video rendering for AI agents', operatingSystem: 'macOS on Apple silicon, Windows and Linux with an NVIDIA RTX card', softwareRequirements: 'Rust 1.99 or newer, ffmpeg', softwareVersion: '0.1.0', isAccessibleForFree: true, license: 'https://www.gnu.org/licenses/gpl-3.0.html', offers: { '@type': 'Offer', price: '0', priceCurrency: 'USD' }, image: SITE + '/m/share-kiln.jpg', installUrl: GH + '/blob/main/docs/START.md', sameAs: [GH], publisher: { '@id': SITE + '/#org' },
  featureList: ['Scenes as text files', 'MCP server with six tools', 'Path tracing and a fast preview renderer', 'Physics, cloth, liquid, smoke and particles', 'Film editing with titles, music and sound', 'Export of light models for games', 'Compares a render with a real video'] };
const code = { '@type': 'SoftwareSourceCode', name: 'kiln-3d', codeRepository: GH, programmingLanguage: 'Rust', license: 'https://www.gnu.org/licenses/gpl-3.0.html', targetProduct: { '@id': SITE + '/#kiln' } };
const film = (id, name, description, file, pic, duration) => ({ '@type': 'VideoObject', '@id': SITE + '/#' + id, name, description, thumbnailUrl: [SITE + '/m/' + pic], uploadDate: DATE + 'T12:00:00+05:30', duration, contentUrl: SITE + '/m/' + file, creator: { '@id': SITE + '/#org' } });
const data = p => {
  if (p.url === '/') return [org, { '@type': 'WebSite', '@id': SITE + '/#site', url: SITE + '/', name: 'Kiln', alternateName: ['Kiln Film', 'Kiln 3D'], publisher: { '@id': SITE + '/#org' } }, app, code,
    film('tokyo-film', 'Tokyo, made with Kiln', 'Cherry blossoms, a stairway of red gates, Shibuya crossing from above and red lanterns. Kiln drew every picture of this film on a Mac mini, in 2 to 18 seconds each.', 'tokyo.mp4', 'tokyo.webp', 'PT18S'),
    film('mole-film', 'A mole gets his first glasses', 'A cartoon drawn with Kiln. It is a remake of a short film by @rezaistudio.', 'mole-full.mp4', 'glasses.webp', 'PT1M54S'),
    { '@type': 'FAQPage', '@id': SITE + '/#questions', mainEntity: faq.map(([q, a]) => ({ '@type': 'Question', name: q, acceptedAnswer: { '@type': 'Answer', text: a.map(plain).join(' ') } })) }];
  const own = p.url === '/make-a-video-with-ai/' ? [film('breakfast-film', 'Breakfast is ready, the film of the guide', 'A bottle, a mug and a plant on a table at a sunny window, then the mug close up. The commands on the page make this film. Kiln rendered it in best quality on a Mac mini in 4 minutes and 34 seconds.', 'breakfast.mp4', 'share-breakfast.jpg', 'PT5.5S')] : [];
  return [org, app, ...own, { '@type': 'TechArticle', '@id': SITE + p.url + '#article', headline: p.name, description: p.desc, url: SITE + p.url, image: SITE + '/m/share-kiln.jpg', datePublished: DATE, dateModified: DATE, author: { '@id': SITE + '/#org' }, publisher: { '@id': SITE + '/#org' }, about: { '@id': SITE + '/#kiln' } },
    { '@type': 'BreadcrumbList', itemListElement: [{ '@type': 'ListItem', position: 1, name: 'Kiln', item: SITE + '/' }, { '@type': 'ListItem', position: 2, name: p.name, item: SITE + p.url }] }];
};

const css = read('style.css').replace(/\/\*[^]*?\*\//g, '').replace(/\s*\n\s*/g, '').replace(/;}/g, '}');
const glue = h => h.replace(/<code>([^<]*)<\/code>/g, (_, t) => `<code>${t.replace(/(^|\s)(--?[a-z][\w-]*)/g, '$1<span>$2</span>')}</code>`);   // a line may break between words, never inside --option
// films wait until they come near; a browser without scripts never loads their pictures, so they lie behind them
const bare = t => { const all = [...new Set([...t.matchAll(/<video[^>]*loading="lazy"[^>]*poster="([^"]+)"/g)].map(m => m[1]))]; return all.length ? `\n<noscript><style>${all.map(x => `[poster="${x}"]{background:url(${x}) 50%/cover}`).join('')}</style></noscript>` : ''; };
const page = p => `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
<title>${p.title}</title>
<meta name="description" content="${p.desc}">
${p.url ? `<link rel="canonical" href="${SITE + p.url}">
<link rel="alternate" type="text/markdown" href="${p.url}index.md" title="This page as markdown">
<meta property="og:type" content="website">
<meta property="og:site_name" content="Kiln">
<meta property="og:title" content="${p.title}">
<meta property="og:description" content="${p.desc}">
<meta property="og:url" content="${SITE + p.url}">
<meta property="og:image" content="${SITE}/m/share-kiln.jpg">
<meta property="og:image:width" content="1200">
<meta property="og:image:height" content="630">
<meta property="og:image:alt" content="The word Kiln in clay letters between red torii gates at night, lit by a paper lantern">
<meta name="twitter:card" content="summary_large_image">` : '<meta name="robots" content="noindex">'}
<meta name="theme-color" content="${p.js ? '#070707' : '#f3f2ee'}">
<link rel="icon" href="/favicon.svg" type="image/svg+xml">
<link rel="icon" href="/favicon-48.png" sizes="48x48" type="image/png">
<link rel="apple-touch-icon" href="/apple-touch-icon.png">
<link rel="manifest" href="/site.webmanifest">
<link rel="preload" href="/f/sg.woff2" as="font" type="font/woff2" crossorigin>
<link rel="preload" href="/f/sgx.woff2" as="font" type="font/woff2" crossorigin>
<style>${css}</style>${bare(read(p.src))}
<script>{const c=document.documentElement.classList;c.add('js');matchMedia('(prefers-reduced-motion: reduce)').matches||c.add('move')}</script>
${p.url ? `<script type="application/ld+json">${JSON.stringify({ '@context': 'https://schema.org', '@graph': data(p) }).replace(/</g, '\\u003c')}</script>` : ''}
</head>
<body>
${nav(p.url)}
${glue(fill(read(p.src))).trim()}
${p.url ? foot : ''}
<script type="module" src="/a/page.js?v=${VER}"></script>${p.js ? `\n<script type="module" src="/a/main.js?v=${VER}"></script>` : p.url ? `\n<script type="module">const m=document.documentElement.classList.contains('move'),o=new IntersectionObserver(e=>e.forEach(({isIntersecting:i,target:v})=>{i?v.play().catch(()=>{}):v.pause()}),{rootMargin:'40% 0px'});document.querySelectorAll('video[loop]').forEach(v=>{m?o.observe(v):v.controls=true})</script>` : ''}
</body>
</html>
`;

/* the same page as markdown */
const inl = h => h.replace(/<(b|strong)>([^]*?)<\/\1>/g, '**$2**').replace(/<code>([^]*?)<\/code>/g, '`$1`').replace(/<a [^>]*href="([^"]+)"[^>]*>([^]*?)<\/a>/g, (_, u, t) => `[${plain(t)}](${u.startsWith('/') ? SITE + u : u.startsWith('#') ? SITE + '/' + u : u})`).replace(/<[^>]+>/g, '').replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&amp;/g, '&').replace(/\s+/g, ' ').trim();
const md = html => {
  let h = html.replace(/<dialog[^]*?<\/dialog>/g, '').replace(/<(p|div|canvas)[^>]*aria-hidden="true"[^>]*>[^]*?<\/\1>/g, '').replace(/<div class="tabs"[^]*?<\/div>/g, '').replace(/<button[^]*?<\/button>/g, '').replace(/<picture>[^]*?<img [^>]*alt="([^"]+)"[^>]*><\/picture>/g, '<p>Picture: $1</p>').replace(/<div class="half">[^]*?<\/div>/g, ''), o = [];
  const re = /<h1[^>]*>([^]*?)<\/h1>|<h2[^>]*>([^]*?)<\/h2>|<h3[^>]*>([^]*?)<\/h3>|<pre([^>]*)>([^]*?)<\/pre>|<table[^>]*>([^]*?)<\/table>|<dt>([^]*?)<\/dt>|<video[^>]*aria-label="([^"]+)"[^>]* src="([^"]+)"[^>]*>|<video[^>]* src="([^"]+)"[^>]*aria-label="([^"]+)"[^>]*>|<img[^>]*alt="([^"]+)"[^>]*>|<figcaption>([^]*?)<\/figcaption>|<p[^>]*>([^]*?)<\/p>|<li[^>]*>(?!<h3)([^]*?)<\/li>|<a class="btn"[^>]*href="([^"]+)"[^>]*>([^]*?)<\/a>|<div><b data-s[^>]*>([^]*?)<\/b>([^]*?)<\/div>/g;
  for (const m of h.matchAll(re)) {
    if (m[1]) o.push('# ' + inl(m[1])); else if (m[2]) o.push('## ' + inl(m[2])); else if (m[3]) o.push('### ' + inl(m[3]));
    else if (m[5] !== undefined) { const f = (m[4].match(/data-for="([^"]+)"/) || [])[1], t = m[5].replace(/<[^>]+>/g, '').replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&amp;/g, '&'); o.push((f ? f + ':\n\n' : '') + '```' + (/^kiln 1/.test(t) ? 'text' : /^(Use Kiln|\$)/.test(t) ? 'text' : t[0] === '{' ? 'json' : 'sh') + '\n' + t + '\n```'); }
    else if (m[6]) { const cap = (m[6].match(/<caption>([^]*?)<\/caption>/) || [])[1], rows = [...m[6].matchAll(/<tr>([^]*?)<\/tr>/g)].map(r => [...r[1].matchAll(/<t[hd][^>]*>([^]*?)<\/t[hd]>/g)].map(c => inl(c[1]).replace(/\|/g, '\\|'))); o.push((cap ? '### ' + inl(cap) + '\n\n' : '') + [rows[0], rows[0].map(() => '---'), ...rows.slice(1)].map(r => '| ' + r.join(' | ') + ' |').join('\n')); }
    else if (m[7]) o.push('### ' + inl(m[7])); else if (m[8]) o.push(`Film: [${m[8]}](${SITE + m[9]})`); else if (m[10]) o.push(`Film: [${m[11]}](${SITE + m[10]})`); else if (m[12]) o.push('Picture: ' + m[12]); else if (m[13]) o.push(inl(m[13]));
    else if (m[14]) o.push(inl(m[14])); else if (m[15]) o.push('- ' + inl(m[15])); else if (m[16]) o.push(`[${plain(m[17])}](${m[16].startsWith('/') ? SITE + m[16] : m[16].startsWith('#') ? SITE + '/' + m[16] : m[16]})`); else if (m[18]) o.push(`- ${inl(m[18])}: ${inl(m[19])}`);
  }
  return o.join('\n\n').replace(/\n\n(- [^\n]+)(?=\n\n- )/g, '\n\n$1').replace(/(^|\n)(- [^\n]+)\n\n(?=- )/g, '$1$2\n').replace(/(^|\n)(- [^\n]+)\n\n(?=- )/g, '$1$2\n') + '\n';
};

const VER = require('crypto').createHash('sha1').update(read('main.js') + read('page.js')).digest('hex').slice(0, 8);
const mds = {};
for (const p of PAGES) { const f = p.url.slice(1); out(f + 'index.html', page(p)); mds[p.url] = md(fill(read(p.src))); out(f + 'index.md', mds[p.url] + `\nPage: ${SITE + p.url}\nUpdated: ${DATE}\n`); }
out('404.html', page({ src: '404.html', title: 'Page not found | Kiln', desc: 'There is no page at this address.' }));
for (const f of ['main.js', 'page.js']) out('a/' + f, read(f));
fs.cpSync(__dirname + '/fonts', O + 'f', { recursive: true });
const skill = text(read('skill.md')); out('skill/kiln-video/SKILL.md', skill);
const llms = text(read('llms.txt')); out('llms.txt', llms);
out('llms-full.txt', llms + PAGES.map(p => `\n\n---\n\n<!-- ${SITE + p.url} -->\n\n` + mds[p.url]).join('') + `\n\n---\n\n<!-- ${SITE}/skill/kiln-video/SKILL.md -->\n\n` + skill);
/* the kit for agents: the plugin as a zip with its list for Claude Code, and the index by which other agents find the skill */
const REPO = [__dirname + '/..', __dirname + '/../bench/two/site'].find(d => fs.existsSync(d + '/skills/kiln/SKILL.md'));
const zip = files => { const z = require('zlib'), parts = [], dir = []; let at = 0; // one small zip without dates, so the same files give the same bytes
  for (const [name, text] of files) { const n = Buffer.from(name), raw = Buffer.isBuffer(text) ? text : Buffer.from(text), d = z.deflateRawSync(raw, { level: 9 }), h = Buffer.alloc(26); h.writeUInt16LE(20, 0); h.writeUInt16LE(0x800, 2); h.writeUInt16LE(8, 4); h.writeUInt16LE(0x21, 8); h.writeUInt32LE(z.crc32(raw), 10); h.writeUInt32LE(d.length, 14); h.writeUInt32LE(raw.length, 18); h.writeUInt16LE(n.length, 22);
    const tail = Buffer.alloc(14); tail.writeUInt32LE(0o100644 * 65536, 6); tail.writeUInt32LE(at, 10); parts.push(Buffer.from('PK\x03\x04'), h, n, d); dir.push(Buffer.from('PK\x01\x02\x14\x03'), h, tail, n); at += 30 + n.length + d.length; }
  const d = Buffer.concat(dir), e = Buffer.alloc(18); e.writeUInt16LE(files.length, 4); e.writeUInt16LE(files.length, 6); e.writeUInt32LE(d.length, 8); e.writeUInt32LE(at, 12); return Buffer.concat([...parts, d, Buffer.from('PK\x05\x06'), e]); };
const sha = t => require('crypto').createHash('sha256').update(t).digest('hex');
const plugin = { name: 'kiln', displayName: 'Kiln', version: '0.1.0', description: 'Make 3D pictures and films from text on your own computer. Connects the Kiln MCP server and adds the whole way from an idea to a finished video.', author: { name: 'Conceptmates', url: 'https://github.com/conceptmates' }, homepage: SITE + '/', repository: GH, license: 'GPL-3.0-or-later', keywords: ['video', '3d', 'animation', 'rendering', 'film', 'blender', 'motion-graphics', 'mcp'] };
const pack = zip([['.claude-plugin/plugin.json', JSON.stringify(plugin, null, 2) + '\n'], ['.claude-plugin/icon.png', fs.readFileSync(__dirname + '/static/icon-512.png')], ['README.md', text(read('plugin.md'))], ['.mcp.json', JSON.stringify({ mcpServers: { kiln: { command: 'kiln', args: ['mcp'] } } }, null, 2) + '\n'], ['skills/kiln/SKILL.md', fs.readFileSync(REPO + '/skills/kiln/SKILL.md')], ['skills/kiln-video/SKILL.md', skill]]);
out('plugin/kiln.zip', pack);
const market = pin => JSON.stringify({ name: 'kilnfilm', description: 'Kiln, an open-source 3D and video studio for AI agents', owner: { name: 'Conceptmates', url: 'https://github.com/conceptmates' }, plugins: [{ name: 'kiln', source: { source: 'archive', url: SITE + '/plugin/kiln.zip', ...(pin ? { sha256: sha(pack) } : {}) }, description: plugin.description, version: plugin.version, homepage: plugin.homepage, repository: GH, license: plugin.license, keywords: plugin.keywords, category: 'media' }] }, null, 2) + '\n';
out('marketplace.json', market(true));
const SKILLS = { 'kiln-video': skill, kiln: fs.readFileSync(REPO + '/skills/kiln/SKILL.md', 'utf8') }, say = t => (t.match(/^description: (.+)$/m) || [])[1], list = Object.entries(SKILLS);
for (const w of ['agent-skills', 'skills']) for (const [n, t] of list) out(`.well-known/${w}/${n}/SKILL.md`, t);
out('.well-known/agent-skills/index.json', JSON.stringify({ $schema: 'https://schemas.agentskills.io/discovery/0.2.0/schema.json', skills: list.map(([name, t]) => ({ name, type: 'skill-md', description: say(t), url: `/.well-known/agent-skills/${name}/SKILL.md`, digest: 'sha256:' + sha(t) })) }, null, 2) + '\n');
out('.well-known/skills/index.json', JSON.stringify({ skills: list.map(([name, t]) => ({ name, description: say(t), files: ['SKILL.md'] })) }, null, 2) + '\n');
out('robots.txt', `# Everybody may read everything, search engines and AI assistants too.\nUser-agent: *\nAllow: /\n\nSitemap: ${SITE}/sitemap.xml\n`);
const FILMED = { '/': [['Tokyo, made with Kiln', 'Cherry blossoms, red gates and Shibuya crossing. Kiln drew every picture of this film.', 'tokyo.mp4', 'share-tokyo.jpg', 18], ['A mole gets his first glasses', 'A cartoon drawn with Kiln, a remake of a short film by @rezaistudio.', 'mole-full.mp4', 'share-mole.jpg', 114]],
  '/make-a-video-with-ai/': [['Breakfast is ready, the film of the guide', 'A bottle, a mug and a plant on a table at a sunny window. The commands on the page make this film.', 'breakfast.mp4', 'share-breakfast.jpg', 5]] };
out('sitemap.xml', `<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9" xmlns:video="http://www.google.com/schemas/sitemap-video/1.1">\n${PAGES.map(p => `<url><loc>${SITE + p.url}</loc><lastmod>${DATE}</lastmod>${FILMED[p.url] ? FILMED[p.url].map(([t, d, f, i, s]) => `<video:video><video:thumbnail_loc>${SITE}/m/${i}</video:thumbnail_loc><video:title>${t}</video:title><video:description>${d}</video:description><video:content_loc>${SITE}/m/${f}</video:content_loc><video:duration>${s}</video:duration></video:video>`).join('') : ''}</url>`).join('\n')}\n</urlset>\n`);
if (KEY) out(KEY + '.txt', KEY + '\n');
const ST = __dirname + '/static/m/', FILMS = fs.existsSync(ST) ? fs.readdirSync(ST).filter(f => f.endsWith('.mp4')) : [];
if (FILMS.length) fs.writeFileSync(__dirname + '/media.txt', fs.readdirSync(ST, { recursive: true }).filter(f => /\.\w+$/.test(f) && !/(^|\/)\./.test(f)).sort().join('\n') + '\n');
/* inside the repository: the files that agents and plugin lists look for in its root */
if (REPO === __dirname + '/..') { const put = (f, t) => { fs.mkdirSync(path.dirname(REPO + '/' + f), { recursive: true }); fs.writeFileSync(REPO + '/' + f, t); }; put('llms.txt', llms); put('skills/kiln-video/SKILL.md', skill); put('.claude-plugin/marketplace.json', market(false)); }
if (FILMS.length) { out('_worker.js', read('worker.js').replace('{{SIZES}}', () => JSON.stringify(Object.fromEntries(FILMS.map(f => ['/m/' + f, fs.statSync(ST + f).size]))))); out('_routes.json', JSON.stringify({ version: 1, include: FILMS.map(f => '/m/' + f), exclude: [] })); }
out('site.webmanifest', JSON.stringify({ name: 'Kiln', short_name: 'Kiln', icons: [{ src: '/icon-192.png', sizes: '192x192', type: 'image/png' }, { src: '/icon-512.png', sizes: '512x512', type: 'image/png' }], background_color: '#070707', theme_color: '#070707', display: 'browser', start_url: '/' }));
out('_headers', `/*\n  X-Content-Type-Options: nosniff\n  Referrer-Policy: strict-origin-when-cross-origin\n/f/*\n  Cache-Control: public, max-age=31536000, immutable\n/m/*\n  Cache-Control: public, max-age=86400, stale-while-revalidate=604800\n/a/*\n  Cache-Control: public, max-age=31536000, immutable\n/llms.txt\n  Content-Type: text/plain; charset=utf-8\n/llms-full.txt\n  Content-Type: text/plain; charset=utf-8\n/skill/*\n  Content-Type: text/markdown; charset=utf-8\n/.well-known/*\n  Access-Control-Allow-Origin: *\n${PAGES.map(p => `${p.url}index.md\n  Content-Type: text/markdown; charset=utf-8\n  Link: <${SITE + p.url}>; rel="canonical"\n`).join('')}`);
const fav = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256"><style>path{fill:#070707}@media(prefers-color-scheme:dark){path{fill:#f3f2ee}}</style><path d="${logo.mark}"/></svg>`; out('favicon.svg', fav);
console.log('version', VER, 'vase lines', lines, PAGES.map(p => p.url + ' ' + p.title.length + '/' + p.desc.length).join('  '));
module.exports = { SITE, KEY, PAGES };
