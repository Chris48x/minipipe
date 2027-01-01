/* Theme names in one place, applied before first paint.
   This runs in <head> on both pages so there's no flash of the wrong palette.
   app.js reads window.MP_THEMES rather than keeping its own copy. */
window.MP_THEMES = [
  { value: 'tokyo',     label: 'Tokyo Night' },
  { value: 'rosepine',  label: 'Rosé Pine' },
  { value: 'gruvbox',   label: 'Gruvbox' },
  { value: 'ayu',       label: 'Ayu Mirage' },
  { value: 'light',     label: 'Light' },
  { value: 'nord',      label: 'Nord' },
  { value: 'solarized', label: 'Solarized' },
  { value: 'hc',        label: 'High contrast' },
];

window.MP_SCENES = [
  { value: 'off',    label: 'No background' },
  { value: 'embers', label: 'Embers' },
  { value: 'matrix', label: 'Matrix' },
  { value: 'sunset', label: 'Sunset' },
  { value: 'aurora', label: 'Aurora' },
];

(function () {
  let t = 'tokyo';
  try { t = localStorage.getItem('mp-theme') || 'tokyo'; } catch (e) {}
  if (!window.MP_THEMES.some((x) => x.value === t)) t = 'tokyo';
  document.documentElement.dataset.theme = t;
})();