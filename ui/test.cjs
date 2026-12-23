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
    const said = [t.unfinished('X', 1), t.unfinished('X, Y', 2), t.active('X', 1), t.active('X, Y', 2), t.d_open, t.d_stopped, t.d_moved('X'), t.d_not_flushed('X'), t.d_sign('X'), t.d_late('X'), t.d_lost('X'), t.unsure('X: e', 1), t.unsure('X: e; Y: e', 2), t.d_moment, t.err.dest_unfinished('X')];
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
