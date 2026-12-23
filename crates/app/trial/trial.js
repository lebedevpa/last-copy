// Only in builds made with `--features trial`. This file is not part of the page and is not in a release build at all:
// the app injects it after the page has loaded. It walks the window by itself for unattended trials and screenshots.
//   LASTCOPY_OLD, LASTCOPY_NEW, LASTCOPY_DEST   the three folders, without the dialogs
//   LASTCOPY_AUTO   pick | answer | open (first heap unfolded) | partly (last heap unticked) | none (nothing ticked) |
//                   twice (a second request for the first heap's rows at once) | collect (collects into LASTCOPY_DEST)
//   LASTCOPY_LANG   en | ru        LASTCOPY_THEME   light | dark        LASTCOPY_TRACE=1   what the page shows, to stderr
(async () => {
  const { invoke } = window.__TAURI__.core, { listen } = window.__TAURI__.event;
  const say = text => invoke('trace', { line: String(text) });
  window.addEventListener('error', e => say('error: ' + e.message));
  window.addEventListener('unhandledrejection', e => say('rejected: ' + JSON.stringify(e.reason)));
  const [mode, forced, theme] = await invoke('trial');
  const auto = mode || '';
  // these run after the page's own handlers for the same events
  listen('checked', e => {
    if (auto === 'open' && e.payload.heaps.length) S.open.add(e.payload.heaps[0].id);
    if (auto === 'partly' && e.payload.heaps.length) S.chosen.delete(e.payload.heaps[e.payload.heaps.length - 1].id);
    if (auto === 'none') S.chosen.clear();
    if (['open', 'partly', 'none'].includes(auto)) paintAnswer();
    say(`answer: ${$('n-only').textContent} ${$('a-title').textContent} | ${$('collect').hidden ? $('a-zero').textContent : $('collect').textContent} | ` + JSON.stringify(e.payload));
    if (auto === 'twice') $('heaps').querySelector('.heap-head')?.click();
    if (auto === 'collect') $('collect').click();        // the app hands back LASTCOPY_DEST instead of opening the dialog
  });
  listen('collected', e => say(`done: ${$('n-done').textContent} ${$('d-title').textContent} | ${$('d-where').textContent} | ` + JSON.stringify(e.payload)));
  listen('failed', e => say('failed: ' + failText(e.payload)));
  const [o, n] = await invoke('preset');
  S.old = o; S.new = n;
  if (theme === 'light' || theme === 'dark') document.documentElement.dataset.theme = theme;
  if (TEXTS[forced]) lang = forced;
  paint();
  say(`ready ${lang} "${document.querySelector('h1').textContent}"`);
  if (auto && auto !== 'pick' && o && n) $('go').click();
})();
