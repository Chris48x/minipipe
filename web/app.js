/* ============================================================
   minipipe — shared Alpine.js layer.
   Components register themselves on the alpine:init event, which is
   the supported extension point; no globals, no load-order games.
   Alpine itself is loaded last, so this file only has to define things.
   ============================================================ */
(() => {
'use strict';

// single source of truth is web/theme.js, loaded in <head> of both pages
const THEMES = (window.MP_THEMES || []).map((t) => t.value);
const THEME_KEY = 'mp-theme';

/* ---- tiny helpers, shared by both pages ---- */

const esc = (s) => String(s ?? '').replace(/[&<>]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;' }[c]));

const clock = (t) => new Date(t * 1000).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', second: '2-digit' });

const dayLabel = (t) => {
  const d = new Date(t * 1000), now = new Date();
  const key = (x) => x.getFullYear() + '-' + x.getMonth() + '-' + x.getDate();
  const yest = new Date(now); yest.setDate(yest.getDate() - 1);
  if (key(d) === key(now)) return 'Today';
  if (key(d) === key(yest)) return 'Yesterday';
  return d.toLocaleDateString([], {
    weekday: 'short', month: 'short', day: 'numeric',
    year: d.getFullYear() !== now.getFullYear() ? 'numeric' : undefined,
  });
};

const durText = (d) => (d >= 60 ? Math.floor(d / 60) + 'm ' + Math.round(d % 60) + 's' : d.toFixed(1) + 's');

const bytes = (n) => {
  n = Number(n) || 0;
  if (n < 1024) return n + ' B';
  if (n < 1048576) return (n / 1024).toFixed(0) + ' KB';
  if (n < 1073741824) return (n / 1024 / 1024).toFixed(1) + ' MB';
  return (n / 1073741824).toFixed(2) + ' GB';
};

const copyText = async (t) => {
  if (navigator.clipboard && navigator.clipboard.writeText) {
    try { return await navigator.clipboard.writeText(t); } catch (e) { /* fall through */ }
  }
  // file:// and older WebView2 have no async clipboard; the textarea trick still works
  const ta = document.createElement('textarea');
  ta.value = t; ta.style.position = 'fixed'; ta.style.opacity = '0';
  document.body.appendChild(ta); ta.select();
  try { document.execCommand('copy'); } catch (e) {}
  ta.remove();
};

/* ---- the shell: theme + toast, mixed into every page's component ---- */

const shell = {
  theme: 'tokyo',
  bytes(n) { return bytes(n); },
  toastMsg: '', toastKind: 'ok', toastOn: false, _toastT: null,

  initShell() {
    let t = 'tokyo';
    try { t = localStorage.getItem(THEME_KEY) || 'tokyo'; } catch (e) {}
    this.setTheme(THEMES.includes(t) ? t : 'tokyo');
  },
  setTheme(t) {
    if (!THEMES.includes(t)) t = 'tokyo';
    this.theme = t;
    document.documentElement.dataset.theme = t;
    try { localStorage.setItem(THEME_KEY, t); } catch (e) {}
  },
  scene: 'off',
  initScene() {
    let s = 'off';
    try { s = localStorage.getItem('mp-scene') || 'off'; } catch (e) {}
    this.setScene(s, true);
  },
  setScene(s, quiet) {
    this.scene = s;
    document.documentElement.dataset.scene = s;
    try { localStorage.setItem('mp-scene', s); } catch (e) {}
    if (window.MP_setScene) window.MP_setScene(s);
  },

  toast(msg, kind) {
    this.toastMsg = msg || 'Saved';
    this.toastKind = kind || 'ok';
    this.toastOn = true;
    clearTimeout(this._toastT);
    this._toastT = setTimeout(() => { this.toastOn = false; }, 1800);
  },

  async post(url, body) {
    const r = await fetch(url, {
      method: 'POST',
      headers: body === undefined ? {} : { 'Content-Type': 'application/json' },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    if (!r.ok) throw new Error(r.status + ' ' + r.statusText);
    return r.json().catch(() => ({}));
  },
};

document.addEventListener('alpine:init', () => {
  const { Alpine } = window;

  // available to every component via $store.themes, so both pages' pickers
  // render from the same list instead of hardcoding <option>s
  Alpine.store('themes', (window.MP_THEMES || []).map((t) => ({ ...t })));
  Alpine.store('scenes', (window.MP_SCENES || []).map((s) => ({ ...s })));

  /* ============ the log page ============ */
  Alpine.data('logPage', () => ({
    ...shell,
    rows: [], q: '', span: 86400, paused: false, err: false,
    hidden: [], liveRows: [], pending: 0,
    lastJson: '', lastFilters: '', _timer: null,

    init() {
      this.initShell();
      this.initScene();
      try { this.hidden = JSON.parse(localStorage.getItem('mp-hidden-src') || '[]'); } catch (e) {}
      addEventListener('keydown', (e) => {
        if (e.key === '/' && document.activeElement !== this.$refs.q) { e.preventDefault(); this.$refs.q.focus(); }
        if (e.key === 'Escape' && document.activeElement === this.$refs.q) this.$refs.q.blur();
      });
      addEventListener('scroll', () => { if (scrollY < 140 && this.pending) this.flushPending(); }, { passive: true });
      this.load();
      this._timer = setInterval(() => this.load(), 8000);
      setInterval(() => this.live(), 2000);
    },

    /* ---- derived state; Alpine re-runs these when rows/hidden/q change ---- */
    get shown() { return this.rows.filter((r) => !this.hidden.includes(r.src)); },
    get chips() {
      const c = {};
      for (const r of this.rows) c[r.src] = (c[r.src] || 0) + 1;
      return Object.keys(c)
        .sort((a, b) => (a === 'mic' ? -1 : b === 'mic' ? 1 : c[b] - c[a]))
        .map((src) => ({ src, n: c[src] }));
    },
    /* Entries grouped by day, newest first, so each label sits directly above its
       own cards. Live partials are attached to the "Today" group rather than
       floating above every separator — otherwise they strand themselves between
       TODAY and YESTERDAY when the range is narrow. */
    get days() {
      const out = [], index = new Map();
      for (const r of this.shown) {
        const label = dayLabel(r.t);
        if (!index.has(label)) { index.set(label, { label, live: [], rows: [] }); out.push(index.get(label)); }
        index.get(label).rows.push(r);
      }
      const live = this.liveRows;
      if (live.length) {
        // "Today" may not exist in the filtered set (e.g. last-hour with no finished segments)
        const today = out.find((g) => g.label === 'Today');
        if (today) today.live = live;
        else out.unshift({ label: 'Now', live, rows: [], liveOnly: true });
      }
      return out;
    },
    get statsText() {
      const rows = this.shown;
      const secs = rows.reduce((a, r) => a + r.dur, 0);
      const words = rows.reduce((a, r) => a + r.text.split(/\s+/).filter(Boolean).length, 0);
      const h = Math.floor(secs / 3600), m = Math.round((secs % 3600) / 60);
      return `${rows.length} ${rows.length === 1 ? 'entry' : 'entries'} · ${h ? h + 'h ' : ''}${m}m · ${words.toLocaleString()} words` +
        (this.q ? ' · searching all history' : '');
    },

    /* ---- rendering helpers used by x-for / x-html ---- */
    clock(t) { return clock(t); },
    durText(d) { return durText(d); },
    key(r) { return r.t + '|' + r.src + '|' + r.text.length; },
    srcClass(s) { return (s === 'mic' || s === 'system' || s === 'file') ? s : 'system'; },
    srcColor(s) { return ({ mic: 'var(--mic)', system: 'var(--sys)', file: 'var(--file)' })[s] || 'var(--acc)'; },
    hl(text, q) {
      if (!q) return esc(text);
      const i = text.toLowerCase().indexOf(q.toLowerCase());
      if (i < 0) return esc(text);
      return esc(text.slice(0, i)) + '<mark>' + esc(text.slice(i, i + q.length)) + '</mark>' + esc(text.slice(i + q.length));
    },

    /* ---- data ---- */
    async load() {
      const since = this.q ? 0 : Math.floor(Date.now() / 1000) - this.span;
      let rows;
      try {
        rows = await (await fetch('/api/log?q=' + encodeURIComponent(this.q) + '&since=' + since + '&limit=1000')).json();
        this.err = false;
      } catch (e) { this.err = true; return; }

      const json = JSON.stringify(rows), filters = this.span + '|' + this.q;
      if (json === this.lastJson && filters === this.lastFilters) return;
      const refiltered = filters !== this.lastFilters;

      // Scrolled down and only appending? Don't yank the view — offer a pill instead.
      if (!refiltered && scrollY > 140) {
        const known = new Set(this.rows.map((x) => this.key(x)));
        const n = rows.filter((r) => !known.has(this.key(r))).length;
        if (n > 0) { this.pending = n; return; }
      }
      this.rows = rows; this.pending = 0; this.lastJson = json; this.lastFilters = filters;
    },
    reload() { this.lastJson = ''; this.lastFilters = ''; this.load(); },
    flushPending() { this.pending = 0; this.lastJson = ''; this.load(); scrollTo({ top: 0, behavior: 'smooth' }); },

    async live() {
      try {
        const l = await (await fetch('/api/live')).json();
        this.liveRows = [['mic', l.mic], ['system', l.system], ['file', l.file]]
          .filter(([, v]) => v && v.text && v.text.trim())
          .map(([s, v]) => ({ src: v.src || s, text: v.text }));
      } catch (e) { /* minipipe restarting */ }
    },

    toggleSrc(s) {
      const i = this.hidden.indexOf(s);
      if (i < 0) this.hidden.push(s); else this.hidden.splice(i, 1);
      try { localStorage.setItem('mp-hidden-src', JSON.stringify(this.hidden)); } catch (e) {}
    },

    async copyOne(r) { await copyText(r.text); this.toast('Copied entry'); },
    async copyAll() {
      if (!this.shown.length) return;
      await copyText(this.shown.map((r) => `${clock(r.t)} [${r.src}] ${r.text}`).join('\n'));
      this.toast('Copied ' + this.shown.length + ' entries');
    },
    async togglePause() {
      this.paused = !this.paused;
      try { await this.post('/api/pause?on=' + (this.paused ? 1 : 0)); } catch (e) { this.paused = !this.paused; return; }
      this.lastJson = ''; this.load();
    },
  }));

  /* ============ the settings page ============ */
  Alpine.data('settingsPage', () => ({
    ...shell,
    loading: true,
    s: {},
    langs: ['en'], installed: [], avail: [],
    pick: '', modelmsg: '', installing: false,
    importbox: '', testout: '', testSrc: '',
    st: { version: '0', entries_today: 0, speed_x: 0, mic_state: 0, sys_state: 0, text_bytes: 0, audio_bytes: 0, audio_on: false, backlog_s: 0 },
    logtail: '',

    init() {
      this.initShell();
      this.initScene();
      this.loadAll();
      this.diags();
      // Meters run at 4Hz — far too chatty for reactivity, and nothing else reads them.
      // Written straight to style.width so the rest of the tree never re-renders.
      setInterval(async () => {
        try {
          const l = await (await fetch('/api/levels')).json();
          for (const m of document.querySelectorAll('[data-meter]')) {
            m.style.width = Math.min(100, (l[m.dataset.meter] || 0) * 300) + '%';
          }
        } catch (e) {}
      }, 250);
    },

    async loadAll() {
      try {
        this.s = await (await fetch('/api/settings')).json();
        const m = await (await fetch('/api/models')).json();
        this.langs = m.langs && m.langs.length ? m.langs : ['en'];
        this.installed = m.installed || [];
        this.avail = (m.available || []).filter((a) => !a.installed);
        if (!this.langs.includes(this.s.lang)) this.s.lang = this.langs[0];
      } catch (e) { /* server still booting */ }
      this.loading = false;
    },

    get bgHint() {
      return this.s.bg
        ? `On: no live partials, greedy decoding, and decoding capped to ${this.s.bg_threads} thread(s). ` +
          'Roughly 12× less decode CPU than live + beam 8. Text still lands in the log, just a few seconds after you stop talking.'
        : 'Log quietly for long runs: no live partials, greedy decoding, and decoding capped to a couple of threads. ' +
          'Text still lands in the log, a few seconds after you stop talking instead of as you speak.';
    },

    async save(k) {
      try { await this.post('/api/settings', { [k]: this.s[k] }); this.toast('Saved'); }
      catch (e) { this.toast('Could not save ' + k, 'err'); }
    },
    // bg changes the decoder thread pool server-side, so both keys go in one round trip
    async saveBg() {
      try { await this.post('/api/settings', { bg: this.s.bg, bg_threads: this.s.bg_threads }); this.toast(this.s.bg ? 'Background mode on' : 'Background mode off'); }
      catch (e) { this.toast('Could not save background mode', 'err'); }
    },

    async test(src) {
      this.testSrc = src; this.testout = 'capturing 3 s…';
      try {
        const r = await (await fetch('/api/test?src=' + src, { method: 'POST' })).json();
        this.testout = r.text ? '\u201c' + r.text + '\u201d' : 'nothing heard';
      } catch (e) { this.testout = 'test failed'; }
    },

    async install() {
      if (!this.pick) return;
      this.installing = true; this.modelmsg = 'Downloading ' + this.pick + '…';
      try {
        const r = await (await fetch('/api/models/install?name=' + encodeURIComponent(this.pick), { method: 'POST' })).json();
        this.modelmsg = r.ok ? 'Installed ' + r.file + ' (' + (r.langs || []).join(', ') + ')' : 'Failed: ' + (r.error || 'unknown');
        await this.loadAll();
      } catch (e) { this.modelmsg = 'Failed: ' + e; }
      this.installing = false;
    },
    async useModel(v) {
      try { await fetch('/api/models/use?name=' + encodeURIComponent(v), { method: 'POST' }); }
      catch (e) { this.toast('Could not switch recognizer', 'err'); return; }
      await this.loadAll(); this.toast('Recognizer switched');
    },

    async prune() {
      try { const r = await (await this.post('/api/prune')).json(); this.toast('Removed ' + r.removed + ' old audio files'); }
      catch (e) { this.toast('Prune failed', 'err'); }
    },
    async delall() {
      try { const r = await (await this.post('/api/delete_audio')).json(); this.toast('Deleted ' + r.removed + ' audio files'); }
      catch (e) { this.toast('Delete failed', 'err'); }
    },
    async importJsonl() {
      const box = this.importbox.trim(); if (!box) return;
      try {
        const r = await (await fetch('/api/import', { method: 'POST', headers: { 'Content-Type': 'application/x-ndjson' }, body: box })).json();
        this.toast('Imported ' + r.added + ' entries'); this.importbox = '';
      } catch (e) { this.toast('Import failed', 'err'); }
    },

    stateText(v) { return ['off', 'starting…', 'streaming', 'failed'][v] || '?'; },
    stateColor(v) { return v === 3 ? 'color:var(--bad)' : v === 2 ? 'color:var(--mic)' : ''; },
    get uptime() {
      const u = this.st.uptime_s || 0, d = Math.floor(u / 86400), h = Math.floor((u % 86400) / 3600), m = Math.floor((u % 3600) / 60);
      return (d ? d + 'd ' : '') + (h ? h + 'h ' : '') + m + 'm';
    },

    async diags() {
      for (;;) {
        try {
          this.st = await (await fetch('/api/status')).json();
          this.logtail = await (await fetch('/api/logtail')).text();
        } catch (e) {}
        await new Promise((r) => setTimeout(r, 5000));
      }
    },
  }));
});

})();