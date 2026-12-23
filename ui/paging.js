// One long list shown page by page.
// Asking for the next page twice before the first answer is back must not show a page twice or skip one
// (found in review: two quick clicks on "Show more" asked for rows 60 twice and lost rows 120-179).
function pager(load, page) {
  let shown = 0, busy = false, round = 0;
  return {
    // Start over: answers still on their way belong to the old list and are dropped.
    reset() { shown = 0; busy = false; round++; },
    // The next page, or null when one is already being fetched or the list was reset meanwhile.
    async next() {
      if (busy) return null;
      busy = true;
      const mine = round, from = shown;
      try {
        const rows = await load(from, page);
        if (mine !== round) return null;
        shown = from + rows.length;
        return rows;
      } finally {
        if (mine === round) busy = false;
      }
    },
    get shown() { return shown; },
  };
}
if (typeof module !== 'undefined') module.exports = { pager };
