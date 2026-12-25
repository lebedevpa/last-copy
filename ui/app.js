// The window: asks the app for folders and answers, shows them. It has no access to files itself.
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const $ = id => document.getElementById(id);
const el = (tag, cls, text) => { const e = document.createElement(tag); if (cls) e.className = cls; if (text != null) e.textContent = text; return e; };
const PAGE = 60;

let lang = localStorage.getItem('lang') || ((navigator.language || 'en').toLowerCase().startsWith('ru') ? 'ru' : 'en');
let T = TEXTS[lang];
// chosen: heaps ticked for collecting. open: heaps unfolded. shown: rows already loaded per list.
const S = { old: null, new: null, answer: null, done: null, mode: 'check', screen: 'pick', tick: null, stopping: false, chosen: new Set(), open: new Set() };
// One pager per list: it hands out each page once, however fast "Show more" is clicked.
const pagers = {};
const pagerOf = (key, args, page) => pagers[key] || (pagers[key] = pager((offset, limit) => invoke('rows', { ...args, offset, limit }), page));

const num = n => new Intl.NumberFormat(lang === 'ru' ? 'ru-RU' : 'en-US').format(n);
function size(b) {
  let i = 0, v = b;
  while (v >= 1000 && i < 4) { v /= 1000; i++; }
  return (i === 0 ? String(v) : v.toFixed(v < 10 ? 1 : 0)).replace('.', lang === 'ru' ? ',' : '.') + ' ' + T.units[i];
}
function show(name) {
  S.screen = name;
  for (const s of ['pick', 'work', 'answer', 'done']) $(s).hidden = s !== name;
  window.scrollTo(0, 0);
}
function failText(f) {
  const e = T.err[f.code] || T.err.io;
  if (typeof e !== 'function') return e;
  return f.code === 'no_space' ? e(size(f.needed), size(f.available)) : e(f.detail);
}

function paint() {
  document.documentElement.lang = lang;
  T = TEXTS[lang];
  $('lang').textContent = T.other;
  for (const e of document.querySelectorAll('[data-t]')) e.textContent = T[e.dataset.t];
  if (typeof paintAbout === 'function') paintAbout();
  for (const w of ['old', 'new']) {
    $('path-' + w).textContent = S[w] ? '‎' + S[w] : '';   // the mark keeps a long path readable when its start is cut off
    $('p-' + w).classList.toggle('set', !!S[w]);
    document.querySelector(`[data-pick="${w}"]`).textContent = S[w] ? T.change : T.choose;
  }
  $('go').disabled = !(S.old && S.new);
  if (S.tick) paintTick(S.tick);
  $('work-title').textContent = S.mode === 'check' ? T.checking : T.collecting;
  $('work-note').textContent = S.mode === 'check' ? T.stop_note_check : T.stop_note_collect;
  $('stop').textContent = S.stopping ? T.stopping : T.stop;
  if (S.answer) paintAnswer();
  if (S.done) paintDone();
}

function paintTick(p) {
  const bar = $('bar');
  let line = '', part = null;
  if (p.phase === 'listing') line = T.listing(num(p.files_done));
  else if (p.phase === 'waiting') line = T.waiting;
  else if (p.phase === 'confirming') line = T.confirming(num(p.files_done));
  else if (p.phase === 'sampling') { line = T.sampling(num(p.files_done), num(p.files_total)); part = p.files_total ? p.files_done / p.files_total : null; }
  else {
    part = p.bytes_total ? p.bytes_done / p.bytes_total : (p.files_total ? p.files_done / p.files_total : 1);
    line = p.phase === 'reading' ? T.reading(size(p.bytes_done), size(p.bytes_total))
      : p.phase === 'rereading' ? T.rereading(num(Math.min(p.files_done + 1, p.files_total)), num(p.files_total), size(p.bytes_done), size(p.bytes_total))
      : T.copying(num(Math.min(p.files_done + 1, p.files_total)), num(p.files_total), size(p.bytes_done), size(p.bytes_total));
  }
  if (part === null) bar.removeAttribute('value'); else bar.value = Math.round(part * 1000);
  $('work-line').textContent = line;
  let eta = '';
  if (p.phase === 'reading' || p.phase === 'copying' || p.phase === 'rereading') {
    if (p.left == null) eta = p.bytes_done >= p.bytes_total ? '' : T.eta_wait;
    else if (p.left < 60) eta = T.eta_soon;
    else { const m = Math.ceil(p.left / 60); eta = m < 60 ? T.eta_min(m) : T.eta_hours(Math.floor(m / 60), m % 60); }
  }
  $('work-eta').textContent = eta;
}

function cell(cls, text, small) {
  const td = el('td', cls, text);
  td.title = text;
  if (small) td.appendChild(el('small', '', small));
  return td;
}
function line(r) {
  const tr = el('tr');
  tr.append(cell('name', r.name || r.folder, r.copies > 1 ? T.copies(r.copies) : ''), cell('folder', r.name ? r.folder : ''),
    r.reason ? cell('size why', T.why[r.reason] || r.reason) : cell('size', size(r.size)));
  return tr;
}
// The plain lists: what could not be checked, what could not be copied.
async function fill(list, reset) {
  const body = $('t-' + list), pg = pagerOf(list, { list }, 200);
  if (reset) { pg.reset(); body.replaceChildren(); }
  const rows = await pg.next();
  if (!rows) return;
  body.append(...rows.map(line));
  const total = { not_checked: S.answer.not_checked, failed: S.done ? S.done.failed + S.done.changed : 0 }[list];
  const more = document.querySelector(`[data-more="${list}"]`);
  if (more) more.hidden = pg.shown >= total || rows.length === 0;
}

// One heap unfolded: photos as small pictures first, then documents, then everything else.
async function fillHeap(h, body, reset) {
  const pg = pagerOf('heap' + h.id, { list: 'heap', heap: h.id }, PAGE);
  if (reset) { pg.reset(); body.replaceChildren(); }
  const rows = await pg.next();
  if (!rows) return;
  body.querySelector('.more')?.remove();
  for (const r of rows) {
    let part = body.querySelector(`[data-kind="${r.kind}"]`);
    if (!part) {
      body.appendChild(el('h3', '', T.kinds[r.kind]));
      part = r.kind === 0 ? el('div', 'thumbs') : el('tbody');
      part.dataset.kind = r.kind;
      if (r.kind === 0) body.appendChild(part); else { const t = el('table'); t.appendChild(part); body.appendChild(t); }
    }
    if (r.kind === 0) {
      const fig = el('figure'); fig.title = r.folder ? `${r.folder}/${r.name}` : r.name;
      const ext = (r.name.split('.').pop() || '').toUpperCase().slice(0, 5);
      const img = el('img'); img.loading = 'lazy'; img.alt = r.name; img.src = `thumb://localhost/${r.picture}`;
      img.onerror = () => fig.replaceChildren(document.createTextNode(ext));   // a format we cannot draw: its name stays readable
      fig.appendChild(img); part.appendChild(fig);
    } else part.appendChild(line(r));
  }
  if (pg.shown < h.files && rows.length) {
    const more = el('button', 'quiet more', T.more); more.type = 'button';
    more.onclick = () => fillHeap(h, body, false);
    body.appendChild(more);
  }
}

function heapTitle(h) {
  if (h.direct) return h.name ? T.heap_direct(h.name) : T.heap_root;
  return h.name || T.heap_root;
}
function paintHeaps() {
  const a = S.answer;
  $('heaps').replaceChildren(...a.heaps.map(h => {
    const box = el('div', 'heap'), top = el('div', 'heap-top'), tick = el('input'), head = el('button', 'heap-head'), body = el('div', 'heap-body');
    tick.type = 'checkbox'; tick.checked = S.chosen.has(h.id); tick.setAttribute('aria-label', heapTitle(h));
    box.classList.toggle('off', !tick.checked);
    tick.onchange = () => { tick.checked ? S.chosen.add(h.id) : S.chosen.delete(h.id); box.classList.toggle('off', !tick.checked); paintChoice(); };
    head.type = 'button';
    const note = [h.parent ? T.heap_in(h.parent) : '', h.whole ? T.heap_whole : ''].filter(Boolean).join(' · ');
    head.append(el('span', 'h-name', heapTitle(h)), el('span', 'h-count', T.heap_count(num(h.files), h.files, size(h.bytes))), el('span', 'h-chev', '›'));
    if (note) head.appendChild(el('span', 'h-note', note));
    const open = on => {
      box.classList.toggle('open', on); body.hidden = !on; head.setAttribute('aria-expanded', on);
      on ? S.open.add(h.id) : S.open.delete(h.id);
      if (on) fillHeap(h, body, true);
    };
    head.onclick = () => open(body.hidden);
    top.append(tick, head); box.append(top, body);
    open(S.open.has(h.id));
    return box;
  }));
}
// The button always says what exactly it will take.
// The app does the counting: a file that lies in two ticked folders is one file.
let choiceRound = 0;
async function paintChoice() {
  const a = S.answer, mine = ++choiceRound;
  const [files, bytes] = await invoke('chosen', { heaps: [...S.chosen] });
  if (mine !== choiceRound) return;
  $('collect').hidden = $('collect-note').hidden = a.only === 0 || files === 0;
  $('collect').textContent = T.collect_n(num(files), files, size(bytes));
  $('a-zero').hidden = !(a.only > 0 && files === 0);
  $('a-zero').textContent = T.zero;
}

function paintAnswer() {
  const a = S.answer;
  $('n-only').textContent = num(a.only);
  $('n-only').parentElement.classList.toggle('calm', a.only === 0);
  $('a-title').textContent = T.only_title(a.only);
  $('a-mean').textContent = a.only === 0 ? (a.not_checked === 0 ? T.mean_zero : '') : T.mean(a.only);
  $('a-sub').textContent = T.sub(num(a.matched), a.matched);
  $('a-bad').hidden = a.not_checked === 0; $('a-bad').textContent = T.bad(num(a.not_checked), a.not_checked);
  $('a-newbad').hidden = a.new_problems === 0; $('a-newbad').textContent = T.newbad(num(a.new_problems), a.new_problems);
  $('a-unfinished').hidden = a.new_unfinished.length === 0; $('a-unfinished').textContent = T.unfinished(a.new_unfinished.join(', '), a.new_unfinished.length);
  $('a-active').hidden = a.new_active.length === 0; $('a-active').textContent = T.active(a.new_active.join(', '), a.new_active.length);
  const unsure = a.new_unsure || [];
  $('a-unsure').hidden = unsure.length === 0; $('a-unsure').textContent = T.unsure(unsure.join('; '), unsure.length);
  // the clock went back, or some times were too fresh: files that had a twin are listed as missing, and why is said
  $('a-clock').hidden = !a.clock_back && !a.time_doubt; $('a-clock').textContent = a.clock_back ? T.clock_back : T.time_doubt(num(a.time_doubt || 0), a.time_doubt || 0);
  $('d-bad').hidden = a.not_checked === 0; $('s-bad').textContent = T.s_bad(num(a.not_checked));
  const skipped = a.skipped.reduce((n, s) => n + s.files, 0);
  $('d-skip').hidden = skipped === 0; $('s-skip').textContent = T.s_skip(num(skipped));
  $('l-skip').replaceChildren(...a.skipped.map(s => el('li', '', `${num(s.files)}: ${T.skip[s.reason] || s.reason}` + (s.bytes ? ` (${size(s.bytes)})` : ''))));
  paintHeaps(); paintChoice();
  if (a.not_checked) fill('not_checked', true);
}

function paintDone() {
  const d = S.done, n = d.copied;
  $('n-done').textContent = num(n);
  // copies that Stop left without the last comparison are named apart and never added to n
  const u = d.unproven || 0;
  $('d-title').textContent = d.stopped ? T.stopped_title(n, u) : T.done_title(n);
  $('d-where').textContent = T.where(d.folder, n);
  // n counts only copies that were in the folder and proven at the very end of the run
  $('n-done').parentElement.classList.toggle('calm', n === 0);
  // No address is shown for copies when there are none.
  $('d-where').hidden = n === 0;
  // Whole copies that could not be vouched for (folder moved, disk error, sign above, changed at the end) are not "half-written".
  const unsure = d.clock_back || d.moved || d.not_flushed || !!d.sign_above || d.late;
  $('d-failed').hidden = d.failed === 0; $('d-failed').textContent = (unsure ? T.d_uncounted : T.d_failed)(num(d.failed), d.failed);
  $('d-unproven').hidden = u === 0; $('d-unproven').textContent = T.d_unproven(num(u), u);
  $('d-changed').hidden = d.changed === 0; $('d-changed').textContent = T.d_changed(num(d.changed), d.changed);
  // A collection that was stopped or could not be vouched for keeps a folder name that says so.
  $('d-open').hidden = d.finished; $('d-open').textContent = d.clock_back ? T.d_clock(d.folder, !!d.named) : d.moved ? T.d_moved(d.folder) : d.not_flushed ? T.d_not_flushed(d.folder) : d.sign_above ? T.d_sign(d.sign_above) : d.late ? T.d_late(d.folder) : d.stopped ? T.d_stopped : T.d_open;
  // The one case where the folder looks finished and is not: said on a line of its own, with the folder.
  $('d-lost').hidden = !d.sign_lost; $('d-lost').textContent = T.d_lost(d.folder);
  $('d-fail').hidden = d.failed + d.changed === 0;
  $('show').hidden = n === 0;
  if (d.failed + d.changed) fill('failed', true);
}

function work(mode) {
  S.mode = mode; S.tick = null; S.stopping = false;
  $('bar').removeAttribute('value'); $('work-line').textContent = ''; $('work-eta').textContent = '';
  paint(); show('work');
}
const startCollect = () => { work('collect'); return invoke('start_collect', { heaps: [...S.chosen] }).catch(f => { show('answer'); throw f; }); };

$('lang').onclick = () => { lang = lang === 'ru' ? 'en' : 'ru'; localStorage.setItem('lang', lang); paint(); };
for (const b of document.querySelectorAll('[data-pick]')) b.onclick = async () => {
  $('pick-error').textContent = '';
  try { const p = await invoke('pick', { which: b.dataset.pick }); if (p) { S[b.dataset.pick] = p; paint(); } }
  catch (f) { $('pick-error').textContent = failText(f); }
};
for (const b of document.querySelectorAll('[data-more]')) b.onclick = () => fill(b.dataset.more, false);
const check = async () => {
  $('pick-error').textContent = ''; S.answer = S.done = null;
  // The working screen goes up first: on small folders the answer arrives before this call even returns.
  work('check');
  try { await invoke('start_check'); } catch (f) { show('pick'); $('pick-error').textContent = failText(f); }
};
$('go').onclick = check;
// The same two places once more: what the done screen says was true at its last look, and this is how to look again.
$('recheck').onclick = check;
$('stop').onclick = () => { S.stopping = true; $('stop').textContent = T.stopping; invoke('cancel'); };
$('again').onclick = () => { S.answer = S.done = null; show('pick'); };
$('back').onclick = () => show('answer');
$('show').onclick = () => invoke('open_collected');
$('collect').onclick = async () => {
  $('a-error').textContent = '';
  try { if (await invoke('pick', { which: 'dest' })) await startCollect(); }
  catch (f) { $('a-error').textContent = failText(f); }
};

listen('progress', e => { S.tick = e.payload; if (S.screen === 'work') paintTick(e.payload); });
listen('checked', e => {
  S.answer = e.payload; S.tick = null; S.open = new Set(); S.chosen = new Set(e.payload.heaps.map(h => h.id));
  paintAnswer(); show('answer');
});
listen('collected', e => { S.done = e.payload; S.tick = null; paintDone(); show('done'); });
listen('failed', e => {
  S.tick = null;
  const back = S.mode === 'collect' ? 'answer' : 'pick';
  $(back === 'answer' ? 'a-error' : 'pick-error').textContent = failText(e.payload);
  show(back);
});

// Version and where the source is. A beta until its author has used it on his own files for a while.
let ABOUT = null;
function paintAbout() {
  if (!ABOUT) return;
  $('about').textContent = T.about(ABOUT[0]);
  $('repo').textContent = ABOUT[1].replace('https://', ''); $('repo').hidden = false;
}
invoke('about').then(a => { ABOUT = a; paintAbout(); }).catch(() => {});
$('repo').onclick = () => invoke('open_repo');

// Two folders given on the command line fill in the two places. Nothing starts by itself: every check and every
// collection begins with a click, and the folder for collected files comes only from the system's dialog.
invoke('preset').then(([o, n]) => { S.old = o; S.new = n; paint(); });
paint();
