/* Animated background scenes for the minipipe UI. Canvas 2D, no dependencies.
   Sits behind everything at z-index 0; the app content stays fully readable.
   Pauses when the tab is hidden and honours prefers-reduced-motion. */
(() => {
'use strict';

const STORE_KEY = 'mp-scene';

/* Each scene draws one frame. ctx/w/h are the canvas; state is per-scene scratch
   space that survives between frames. Colours come from the active CSS theme so
   scenes follow the palette rather than fighting it. */
const cssVar = (el, name) => getComputedStyle(el).getPropertyValue(name).trim();

function makeScene(name, label, draw, init) {
  return { name, label, draw, init };
}

/* ---- matrix: falling glyph columns ---- */
const GLYPHS = 'ｱｲｳｴｵｶｷｸｹｺｻｼｽｾｿﾀﾁﾂﾃﾄﾅﾆﾇﾈﾉﾊﾋﾌﾍﾎﾏﾐﾑﾒﾓﾔﾕﾖﾗﾘﾙﾚﾛﾜ0123456789:･ﾟ';
const matrix = makeScene('matrix', 'Matrix', (ctx, w, h, st, t) => {
  const size = 15;
  if (!st.cols || st.size !== size) {
    st.size = size;
    st.cols = Math.ceil(w / size);
    st.y = new Array(st.cols).fill(0).map(() => Math.random() * -h / size);
    st.speed = new Array(st.cols).fill(0).map(() => 0.35 + Math.random() * 0.5);
  }
  ctx.fillStyle = 'rgba(0,0,0,0.14)';
  ctx.fillRect(0, 0, w, h);
  const acc = cssVar(document.documentElement, '--mic') || '#9ece6a';
  ctx.font = size + 'px ui-monospace, monospace';
  ctx.textBaseline = 'top';
  for (let i = 0; i < st.cols; i++) {
    st.y[i] += st.speed[i];
    const x = i * size, y = st.y[i] * size;
    if (y > h + size * 20) { st.y[i] = Math.random() * -20; st.speed[i] = 0.35 + Math.random() * 0.5; }
    // bright head, dim tail
    ctx.fillStyle = acc;
    ctx.globalAlpha = 0.85;
    ctx.fillText(GLYPHS[(Math.random() * GLYPHS.length) | 0], x, y);
    ctx.globalAlpha = 0.28;
    for (let k = 1; k < 12; k++) {
      ctx.fillText(GLYPHS[(Math.random() * GLYPHS.length) | 0], x, y - k * size);
    }
    ctx.globalAlpha = 1;
  }
}, () => ({ cols: 0 }));

/* ---- sunset: gradient sky, sun, drifting cloud bands ---- */
const sunset = makeScene('sunset', 'Sunset', (ctx, w, h, st, t) => {
  const horizon = h * 0.60;
  const sky = ctx.createLinearGradient(0, 0, 0, horizon);
  sky.addColorStop(0, '#1a1030');
  sky.addColorStop(0.42, '#5c2547');
  sky.addColorStop(0.74, '#b8503a');
  sky.addColorStop(1, '#e89a55');
  ctx.fillStyle = sky;
  ctx.fillRect(0, 0, w, horizon);

  // sun sits low and small; the old one was a huge grey disc that read as a stain
  const cx = w * 0.5, cy = horizon - h * 0.07 + Math.sin(t / 6000) * 5;
  const r = Math.min(w, h) * 0.055;
  const glow = ctx.createRadialGradient(cx, cy, r * 0.1, cx, cy, r * 6);
  glow.addColorStop(0, 'rgba(255,206,140,0.42)');
  glow.addColorStop(0.35, 'rgba(255,150,90,0.14)');
  glow.addColorStop(1, 'rgba(255,150,90,0)');
  ctx.fillStyle = glow;
  ctx.fillRect(0, 0, w, horizon);
  ctx.fillStyle = '#ffce8c';
  ctx.beginPath(); ctx.arc(cx, cy, r, 0, Math.PI * 2); ctx.fill();

  // thin cloud bands, low opacity so they don't turn into grey smears
  for (let i = 0; i < 6; i++) {
    const y = horizon - 18 - i * 22;
    const off = ((t / (70 + i * 28)) % (w + 500)) - 250;
    ctx.globalAlpha = 0.10;
    ctx.fillStyle = i % 2 ? '#ffb37a' : '#7d3d5e';
    ctx.beginPath();
    ctx.ellipse(off, y, 220 + i * 60, 6 + i * 1.6, 0, 0, Math.PI * 2);
    ctx.fill();
  }
  ctx.globalAlpha = 1;

  // water with a soft shimmering column under the sun
  const sea = ctx.createLinearGradient(0, horizon, 0, h);
  sea.addColorStop(0, '#2e1c38');
  sea.addColorStop(1, '#120c1e');
  ctx.fillStyle = sea;
  ctx.fillRect(0, horizon, w, h - horizon);
  const refl = ctx.createLinearGradient(0, horizon, 0, h);
  refl.addColorStop(0, 'rgba(255,190,120,0.20)');
  refl.addColorStop(1, 'rgba(255,190,120,0)');
  ctx.fillStyle = refl;
  ctx.fillRect(cx - w * 0.06, horizon, w * 0.12, h - horizon);
  ctx.globalAlpha = 0.20;
  ctx.strokeStyle = '#ffc98a';
  ctx.lineWidth = 1;
  for (let i = 0; i < 20; i++) {
    const y = horizon + 8 + i * ((h - horizon) / 20);
    const wob = Math.sin(t / 620 + i * 0.9) * 14;
    const spread = 40 + i * 5;
    ctx.beginPath();
    ctx.moveTo(cx - spread + wob, y);
    ctx.lineTo(cx + spread + wob, y);
    ctx.stroke();
  }
  ctx.globalAlpha = 1;
});

/* ---- aurora: soft drifting ribbons ---- */
const aurora = makeScene('aurora', 'Aurora', (ctx, w, h, st, t) => {
  ctx.clearRect(0, 0, w, h);
  const bands = [
    { c: '#7aa2f7', y: 0.30, a: 90, s: 1.0 },
    { c: '#9ccfd8', y: 0.42, a: 60, s: 1.5 },
    { c: '#bb9af7', y: 0.54, a: 45, s: 0.7 },
  ];
  for (const b of bands) {
    ctx.beginPath();
    ctx.moveTo(0, h);
    for (let x = 0; x <= w; x += 12) {
      const y = h * b.y + Math.sin(x / 220 + t / (2600 / b.s)) * b.a
                      + Math.sin(x / 90 + t / 1700) * (b.a * 0.25);
      ctx.lineTo(x, y);
    }
    ctx.lineTo(w, h);
    ctx.closePath();
    const g = ctx.createLinearGradient(0, h * b.y - b.a, 0, h);
    g.addColorStop(0, b.c + '00');
    g.addColorStop(0.35, b.c + '26');
    g.addColorStop(1, b.c + '00');
    ctx.fillStyle = g;
    ctx.fill();
  }
  // sparse stars
  if (!st.stars) {
    st.stars = Array.from({ length: 70 }, () => ({ x: Math.random(), y: Math.random() * 0.6, r: Math.random() * 1.2 + 0.3 }));
  }
  ctx.fillStyle = '#e6edf3';
  for (const s of st.stars) {
    ctx.globalAlpha = 0.25 + 0.35 * Math.abs(Math.sin(t / 1400 + s.x * 10));
    ctx.beginPath(); ctx.arc(s.x * w, s.y * h, s.r, 0, Math.PI * 2); ctx.fill();
  }
  ctx.globalAlpha = 1;
});

/* ---- embers: slow rising particles, the quietest of the lot ---- */
const embers = makeScene('embers', 'Embers', (ctx, w, h, st, t) => {
  ctx.clearRect(0, 0, w, h);
  if (!st.p) st.p = Array.from({ length: 60 }, () => ({
    x: Math.random(), y: Math.random(), r: Math.random() * 2 + 0.6, v: 0.00004 + Math.random() * 0.00009, d: Math.random() * 6,
  }));
  const acc = cssVar(document.documentElement, '--acc') || '#7aa2f7';
  ctx.fillStyle = acc;
  for (const p of st.p) {
    p.y -= p.v * 16;
    if (p.y < -0.02) { p.y = 1.02; p.x = Math.random(); }
    ctx.globalAlpha = 0.10 + 0.16 * Math.abs(Math.sin(t / 1800 + p.d));
    ctx.beginPath(); ctx.arc(p.x * w + Math.sin(t / 2500 + p.d) * 12, p.y * h, p.r, 0, Math.PI * 2); ctx.fill();
  }
  ctx.globalAlpha = 1;
});

const SCENES = [
  makeScene('off', 'Off', () => {}),
  embers, matrix, sunset, aurora,
];

function start() {
  const cv = document.getElementById('scene');
  if (!cv) return;
  // getContext can be missing, throw (jsdom), or return null after context loss —
  // treat all of them as "no scene" rather than letting it take the page down.
  let ctx = null;
  try { ctx = typeof cv.getContext === 'function' ? cv.getContext('2d') : null; } catch (e) { ctx = null; }
  if (!ctx) return;

  const reduce = matchMedia('(prefers-reduced-motion: reduce)').matches;
  let cur = 'off', state = {}, raf = 0, w = 0, h = 0, dpr = 1;

  function resize() {
    dpr = Math.min(devicePixelRatio || 1, 2);   // cap it; retina 3x is wasted on a soft gradient
    w = innerWidth; h = innerHeight;
    cv.width = Math.round(w * dpr); cv.height = Math.round(h * dpr);
    cv.style.width = w + 'px'; cv.style.height = h + 'px';
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    state = {};                              // scene scratch must be rebuilt for the new size
  }

  function frame(t) {
    const s = SCENES.find((x) => x.name === cur);
    if (s && s !== SCENES[0]) { try { s.draw(ctx, w, h, state, t); } catch (e) { /* never let a scene kill the UI */ } }
    raf = requestAnimationFrame(frame);
  }

  function setScene(name) {
    cur = SCENES.some((s) => s.name === name) ? name : 'off';
    state = {};
    document.documentElement.dataset.scene = cur;
    try { localStorage.setItem(STORE_KEY, cur); } catch (e) {}
    cv.style.display = cur === 'off' ? 'none' : 'block';
    if (cur === 'off') { ctx.clearRect(0, 0, w, h); }
    dispatchEvent(new CustomEvent('mp:scene', { detail: cur }));
  }

  resize();
  addEventListener('resize', () => { resize(); }, { passive: true });
  document.addEventListener('visibilitychange', () => {
    if (document.hidden) { cancelAnimationFrame(raf); raf = 0; }
    else if (!raf && cur !== 'off' && !reduce) raf = requestAnimationFrame(frame);
  });

  // the picker's list comes from window.MP_SCENES (theme.js, loaded in <head>);
  // this only exposes the setter so the Alpine component can drive it
  window.MP_setScene = setScene;
  window.MP_scene = () => cur;

  let saved = 'off';
  try { saved = localStorage.getItem(STORE_KEY) || 'off'; } catch (e) {}
  setScene(saved);
  if (!reduce) raf = requestAnimationFrame(frame);
  else if (cur !== 'off') { const s = SCENES.find((x) => x.name === cur); if (s) s.draw(ctx, w, h, state, 0); }
}

if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', start);
else start();

})();