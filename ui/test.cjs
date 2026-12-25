// Tests for the page's own logic, without a window: node ui/test.cjs
const assert = require('node:assert');
const fs = require('node:fs');
const path = require('node:path');
const { pager } = require('./paging.js');
const read = f => fs.readFileSync(path.join(__dirname, f), 'utf8');

(async () => {
  // q25: two clicks on "Show more" before the first answer arrives
  const all = Array.from({ length: 201 }, (_, i) => 'f' + i), asked = [];
  const slow = (offset, limit) => new Promise(r => setTimeout(() => { asked.push(offset); r(all.slice(offset, offset + limit)); }, 5));
  const p = pager(slow, 60), seen = [];
  const take = async () => { const rows = await p.next(); if (rows) seen.push(...rows); };
  await take();
  await Promise.all([take(), take(), take()]);
  await take(); await take(); await take();
  assert.deepStrictEqual(asked, [0, 60, 120, 180, 201], 'every page is asked for once: ' + asked);
  assert.deepStrictEqual(seen, all, 'every row is shown once, none is lost');

  // a list that is reset while a page is on its way does not get that page
  const q = pager(slow, 60), late = q.next();
  q.reset();
  assert.strictEqual(await late, null);
  assert.strictEqual(q.shown, 0);
  assert.strictEqual((await q.next()).length, 60);

  // a failed request does not lock the list
  let fail = true;
  const r = pager(async (o, l) => { if (fail) { fail = false; throw new Error('x'); } return all.slice(o, o + l); }, 60);
  await assert.rejects(r.next());
  assert.strictEqual((await r.next()).length, 60);

  // q17: the list of files that were not copied can be continued past its first page
  const html = read('index.html'), app = read('app.js');
  assert.ok(/data-more="failed"/.test(html), 'the "not copied" list has a Show more button');
  assert.ok(/failed:\s*S\.done \? S\.done\.failed \+ S\.done\.changed/.test(app), 'its total counts every file that was not copied');
  assert.ok(html.indexOf('paging.js') < html.indexOf('app.js'), 'paging.js is loaded before app.js');

  // every text exists in both languages, and functions take the same number of arguments
  global.window = {};
  require('./texts.js');
  const { en, ru } = window.TEXTS;
  const walk = (a, b, where) => {
    assert.deepStrictEqual(Object.keys(a).sort(), Object.keys(b).sort(), 'same keys in ' + where);
    for (const k of Object.keys(a)) {
      assert.strictEqual(typeof a[k], typeof b[k], where + k);
      if (typeof a[k] === 'function') assert.strictEqual(a[k].length, b[k].length, 'arguments of ' + where + k);
      if (a[k] && typeof a[k] === 'object' && !Array.isArray(a[k])) walk(a[k], b[k], where + k + '.');
    }
  };
  walk(en, ru, '');
  for (const m of app.matchAll(/\bT\.([a-z_]+)\b/g)) assert.ok(m[1] in en, 'app.js uses a text that does not exist: ' + m[1]);
  for (const m of html.matchAll(/data-t="([a-z_]+)"/g)) assert.ok(m[1] in en, 'index.html uses a text that does not exist: ' + m[1]);
  // q48, q54, q55: nowhere does the window advise to delete a folder; an unfinished one is for the person to look into
  for (const [lang, t] of [['en', en], ['ru', ru]]) {
    const said = [t.unfinished('X', 1), t.unfinished('X, Y', 2), t.active('X', 1), t.active('X, Y', 2), t.d_open, t.d_stopped, t.d_moved('X'), t.d_not_flushed('X'), t.d_sign('X'), t.d_late('X'), t.d_lost('X'), t.unsure('X: e', 1), t.unsure('X: e; Y: e', 2), t.d_moment, t.err.dest_unfinished('X'), t.clock_back, t.time_doubt('3', 3), t.time_doubt('1', 1), t.d_clock('X', false), t.d_clock('X', true), t.d_unproven('1', 1), t.d_unproven('3', 3), t.stopped_title(0, 2), t.waiting, t.rereading('1', '2', 'x', 'y')];
    for (const line of said) assert.ok(typeof line === 'string' && !/delet|remov|eras|удали|удаля|уничтож|убери|убрать|стереть|стирать|сотри/i.test(line), lang + ' advises to delete: ' + line);
  }
  assert.ok(/id="a-active"/.test(html) && /T\.active\(/.test(app), 'a running collection has its own line');
  // fourth review round: the refusal and the warning name the folder and the sign and give the way out; the done screen says "true at the last look"
  for (const t of [en, ru]) {
    for (const line of [t.unfinished('/x/photos', 1), t.err.dest_unfinished('/x/photos')]) {
      assert.ok(line.includes('/x/photos') && line.includes('.last-copy-not-finished'), line);
      assert.ok(/clean folder outside|чистую папку вне/.test(line), line);
    }
    assert.ok(/check again|проверь ещё раз/i.test(t.d_moment) && t.recheck && t.skip.partial);
  }
  assert.ok(/id="d-moment"/.test(html) && /id="recheck"/.test(html) && /\$\('recheck'\)\.onclick = check/.test(app));
  // the wait before reading has a line of its own, and so has the last reading of the copies; a clock set back is said
  // on the answer and on the done screen, and never as "found" or "copied"
  assert.ok(/p\.phase === 'waiting'\) line = T\.waiting/.test(app) && /p\.phase === 'rereading' \? T\.rereading\(/.test(app), 'waiting and the last reading are shown');
  assert.ok(/id="a-clock"/.test(html) && /a\.clock_back \? T\.clock_back : T\.time_doubt\(/.test(app) && /d\.clock_back \? T\.d_clock\(d\.folder, !!d\.named\)/.test(app));
  for (const t of [en, ru]) {
    assert.ok(t.waiting.length > 20 && !/\$\{/.test(t.waiting));
    assert.ok(/again|ещё раз|заново/.test(t.clock_back) && /again|заново/.test(t.d_clock('/x', false)) && t.d_clock('/x', true).includes('/x'));
    // a clock set back at the very end: the folder has its real name, and the window does not call it "not finished" by name
    assert.ok(/not confirmed|не подтверждена/.test(t.d_clock('/x', true)) && !/says so in its name|сказано в имени/.test(t.d_clock('/x', true)));
    assert.ok(/says so in its name|сказано в имени/.test(t.d_clock('/x', false)));
  }
  // copies that Stop left without the last comparison: a line of their own, never added to the number of copies, and
  // the title does not say "nothing was copied" over a folder that holds them
  assert.ok(/id="d-unproven"/.test(html) && /\$\('d-unproven'\)\.hidden = u === 0/.test(app) && /T\.stopped_title\(n, u\)/.test(app) && /const d = S\.done, n = d\.copied;/.test(app));
  for (const t of [en, ru]) {
    assert.ok(/not compared|не сверено/.test(t.d_unproven('2', 2)) && /not counted|не считаются/.test(t.d_unproven('2', 2)) && t.d_unproven('2', 2).includes('2'));
    assert.notStrictEqual(t.stopped_title(0, 2), t.stopped_title(0, 0));
    assert.ok(/compared|сверили/.test(t.stopped_title(0, 2)) && t.stopped_title(0) === t.stopped_title(0, 0));
  }
  // the page itself, fed with ticks as the app sends them: the wait shows its own line and a bar without a value;
  // the last reading shows its line, a bar and the time left
  for (const lang of ['en', 'ru']) {
    const vm = require('node:vm'), events = {}, fields = {};
    const field = id => fields[id] ??= { classList: { toggle() {} }, removeAttribute(k) { delete this[k]; } };
    const ctx = vm.createContext({
      localStorage: { getItem: () => lang }, scrollTo() {},
      document: { documentElement: {}, getElementById: field, querySelector: field, querySelectorAll: () => [] },
      __TAURI__: { core: { invoke: async name => name === 'preset' ? ['old', 'new'] : undefined }, event: { listen: (name, f) => { events[name] = f; } } },
    });
    ctx.window = ctx;
    for (const name of ['texts', 'paging', 'app']) vm.runInContext(read(name + '.js'), ctx);
    await new Promise(r => setImmediate(r));
    await field('go').onclick();
    const t = ctx.TEXTS[lang];
    events.progress({ payload: { phase: 'waiting', files_done: 0, files_total: 0, bytes_done: 0, bytes_total: 0 } });
    assert.strictEqual(field('work-line').textContent, t.waiting);
    assert.strictEqual(field('bar').value, undefined, 'the wait has no percentage');
    assert.strictEqual(field('work-eta').textContent, '');
    events.progress({ payload: { phase: 'rereading', files_done: 1, files_total: 4, bytes_done: 500, bytes_total: 1000, left: 120 } });
    assert.ok(field('work-line').textContent.startsWith(t.rereading('2', '4', '', '').slice(0, 20)), field('work-line').textContent);
    assert.strictEqual(field('bar').value, 500);
    assert.strictEqual(field('work-eta').textContent, t.eta_min(2));
  }
  // the page holds no way to start anything by itself: unattended trials live outside ui/, behind a build feature
  for (const f of fs.readdirSync(__dirname).filter(n => /\.(js|html|css)$/.test(n) && n !== 'test.cjs')) {
    const text = read(f);
    for (const word of ['LASTCOPY', "invoke('trace'", "invoke('trial'", 'auto ===', '.click()']) assert.ok(!text.includes(word), `${f} holds "${word}"`);
  }
  const starts = [...app.matchAll(/invoke\('(start_collect|start_check)'/g)].length;
  assert.strictEqual(starts, 2, 'a check and a collection are each started in exactly one place');
  assert.ok(/\$\('collect'\)\.onclick = async \(\) => \{[^}]*invoke\('pick', \{ which: 'dest' \}\)\) await startCollect\(\)/s.test(app), 'collecting starts only from the Collect button, after the folder dialog');
  assert.ok(/const check = async/.test(app) && /\$\('go'\)\.onclick = check/.test(app), 'checking starts only from a button');
  console.log('ui tests: ok');
})().catch(e => { console.error(e); process.exit(1); });
