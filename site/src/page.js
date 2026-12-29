// the top line: away while you read on, back when you scroll up, and never white on white
{
  const nav = document.querySelector('.nav'), paper = [...document.querySelectorAll('.on-paper')]; let was = scrollY, ask = 0;
  const look = () => { ask = 0; const y = scrollY, d = y - was, top = y < innerHeight * .12; if (top || Math.abs(d) > 5) { nav.classList.toggle('away', !top && d > 0); was = y; } nav.classList.toggle('solid', !top);
    nav.classList.toggle('ink', paper.some(e => { const r = e.getBoundingClientRect(); return r.top <= 32 && r.bottom > 32 && !e.classList.contains('open'); })); };
  addEventListener('scroll', () => { ask ||= requestAnimationFrame(look); }, { passive: true }); look();
}
// copy buttons and the switch between agents, on every page
for (const box of document.querySelectorAll('.cmd')) {
  const b = document.createElement('button'), t = () => box.querySelector('pre:not([hidden])').textContent.trim(); b.type = 'button'; b.textContent = 'Copy'; box.append(b);
  b.addEventListener('click', async () => { try { await navigator.clipboard.writeText(t()); b.textContent = 'Copied'; } catch { const r = document.createRange(); r.selectNodeContents(box.querySelector('pre:not([hidden])')); getSelection().removeAllRanges(); getSelection().addRange(r); b.textContent = 'Selected'; } setTimeout(() => b.textContent = 'Copy', 1800); });
}
for (const tabs of document.querySelectorAll('.tabs')) {
  const all = [...tabs.children], boxes = [...tabs.nextElementSibling.querySelectorAll('pre')], pick = i => all.forEach((t, k) => { t.setAttribute('aria-selected', k === i); t.tabIndex = k === i ? 0 : -1; boxes[k].hidden = k !== i; });
  boxes.forEach((b, k) => { b.id = 'agent-' + k; b.setAttribute('role', 'tabpanel'); b.setAttribute('aria-label', all[k].textContent); all[k].setAttribute('aria-controls', b.id); });
  all.forEach((t, i) => { t.addEventListener('click', () => pick(i)); t.addEventListener('keydown', e => { const d = { ArrowRight: 1, ArrowLeft: -1 }[e.key]; if (!d) return; const k = (i + d + all.length) % all.length; pick(k); all[k].focus(); }); }); pick(0);
}
