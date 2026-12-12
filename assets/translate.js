// Live page translation for the Rust desktop builds (GTK4 and Windows). The browser does the fetching:
// this script finds the text on the page, sends it out in batches and puts the translations back in place,
// keeping links and other inline elements (so they still work). Text that appears later (infinite scroll,
// chat, comments) is translated as it shows up, and only what is near the screen is sent.
//
// Host messages (post): {t:'hello', lang} -> __mbTr.cfg({target, always, never})
//                       {t:'tr', id, q:[html...], tl} -> __mbTr.got(id, [html...] | null, srcLang)
//                       {t:'pref', target? | always? | never? | unalways? }
(() => {
  if (window.__mbTr || !/^https?:$/.test(location.protocol) || window.top !== window) return;

  const post = (o) => {
    try {
      if (window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.mbtr) {
        window.webkit.messageHandlers.mbtr.postMessage(JSON.stringify(o));
      } else if (window.ipc && window.ipc.postMessage) {
        window.ipc.postMessage(JSON.stringify({ k: 's', ch: 'tr:msg', a: [o] }));
      }
    } catch (e) {}
  };

  const SKIP = new Set(['SCRIPT', 'STYLE', 'NOSCRIPT', 'TEXTAREA', 'INPUT', 'SELECT', 'OPTION', 'CODE', 'PRE', 'SVG', 'MATH',
    'CANVAS', 'IFRAME', 'KBD', 'SAMP', 'VAR', 'TEMPLATE', 'VIDEO', 'AUDIO', 'OBJECT', 'EMBED', 'HEAD', 'TITLE']);
  const INLINE = new Set(['A', 'B', 'I', 'EM', 'STRONG', 'SPAN', 'SMALL', 'U', 'MARK', 'SUB', 'SUP', 'ABBR', 'CITE', 'Q', 'S',
    'DEL', 'INS', 'LABEL', 'FONT', 'TIME', 'BDI', 'BDO', 'DFN', 'BR', 'WBR', 'IMG', 'BIG', 'TT', 'STRIKE', 'DATA']);
  const LETTER = /\p{L}/u;
  const HOST_ID = 'mb-translate-host';

  const navLang = () => { const l = navigator.language || 'en'; return /^zh/i.test(l) ? (/tw|hk|hant/i.test(l) ? 'zh-TW' : 'zh-CN') : l.split('-')[0].toLowerCase(); };
  let cfg = { target: navLang(), always: [], never: [] };
  let on = false, offered = false, closed = false, failed = false;
  let srcLang = '';
  let seq = 0, inflight = 0;
  const pending = new Map();      // request id -> [units]
  const queue = [];               // units waiting to be sent
  const queued = new WeakSet();
  const done = new WeakSet();     // units translated now
  const touched = [];             // [{unit, kids?, text?}] to undo
  const ours = new WeakSet();     // nodes we made (their changes are not the page's)
  const watchMap = new Map();     // observed element -> [units]
  let io = null, mo = null, flushTimer = 0;

  const skipEl = (el) => SKIP.has(el.tagName) || el.id === HOST_ID || el.isContentEditable
    || el.getAttribute('translate') === 'no' || (el.classList && el.classList.contains('notranslate'));

  // an element whose content is only text and inline elements: sent as one piece so the sentence stays whole
  const inlineOnly = (el) => {
    for (const c of el.childNodes) {
      if (c.nodeType === 1) {
        if (!INLINE.has(c.tagName) || skipEl(c) || !inlineOnly(c)) return false;
      } else if (c.nodeType !== 3 && c.nodeType !== 8) return false;
    }
    return true;
  };
  const hasText = (n) => LETTER.test(n.textContent || '');

  function collect(root, out) {
    if (root.nodeType === 3) {
      if (hasText(root) && root.parentElement && !skipEl(root.parentElement) && !inUnit(root)) out.push(root);
      return;
    }
    if (root.nodeType !== 1 || skipEl(root)) return;
    if (root.closest && root.closest('[translate="no"],.notranslate,#' + HOST_ID)) return;
    if (!hasText(root)) return;
    if (inlineOnly(root) && !INLINE.has(root.tagName)) { if (!inUnit(root)) out.push(root); return; }
    for (const c of root.childNodes) {
      if (c.nodeType === 3) { if (hasText(c)) out.push(c); }
      else if (c.nodeType === 1) {
        if (INLINE.has(c.tagName) && inlineOnly(c) && !skipEl(c)) { if (hasText(c)) out.push(c); }
        else collect(c, out);
      }
    }
  }
  const inUnit = (n) => { for (let p = n.parentNode; p; p = p.parentNode) if (done.has(p) || queued.has(p)) return true; return false; };

  const esc = (s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
  // unit -> "text <a i=0>link</a> text"; the elements are kept in order in els
  function serialize(unit, els, inner) {
    if (unit.nodeType === 3) return esc(unit.nodeValue.trim());
    let s = '';
    for (const c of unit.childNodes) {
      if (c.nodeType === 3) s += esc(c.nodeValue);
      else if (c.nodeType === 1) {
        const k = els.length; els.push(c);
        s += '<a i=' + k + '>' + serialize(c, els, true) + '</a>';
      }
    }
    return inner ? s : s.trim();
  }

  const ENT = { amp: '&', lt: '<', gt: '>', quot: '"', apos: "'", nbsp: ' ', '#39': "'" };
  const unesc = (s) => s.replace(/&(#x[0-9a-f]+|#\d+|\w+);/gi, (m, e) => {
    if (e[0] === '#') { const n = e[1] === 'x' || e[1] === 'X' ? parseInt(e.slice(2), 16) : parseInt(e.slice(1), 10); return isNaN(n) ? m : String.fromCodePoint(n); }
    return ENT[e.toLowerCase()] != null ? ENT[e.toLowerCase()] : m;
  });

  // "text <a i=0>link</a>" -> nodes, reusing the original elements so links and their handlers keep working
  function rebuild(html, els, used) {
    const root = { kids: [] };
    const stack = [root];
    const re = /<a\s+i\s*=\s*"?(\d+)"?\s*>|<\/a\s*>/gi;
    let last = 0, m;
    const text = (t) => { if (t) stack[stack.length - 1].kids.push(unesc(t)); };
    while ((m = re.exec(html))) {
      text(html.slice(last, m.index));
      last = re.lastIndex;
      if (m[1] != null) {
        const node = { k: +m[1], kids: [] };
        stack[stack.length - 1].kids.push(node);
        stack.push(node);
      } else if (stack.length > 1) stack.pop();
    }
    text(html.slice(last));
    const make = (n) => {
      if (typeof n === 'string') { const t = document.createTextNode(n); ours.add(t); return t; }
      let el = els[n.k];
      if (!el) return document.createTextNode('');
      if (used.has(n.k)) el = el.cloneNode(false); else used.add(n.k);
      if (el.tagName !== 'BR' && el.tagName !== 'IMG' && el.tagName !== 'WBR') {
        touched.push({ unit: el, kids: Array.from(el.childNodes) });
        el.replaceChildren(...n.kids.map(make));
      }
      return el;
    };
    return root.kids.map(make);
  }

  function apply(unit, html) {
    if (!unit.isConnected) return;
    if (unit.nodeType === 3) {
      const v = unit.nodeValue;
      const lead = v.match(/^\s*/)[0], trail = v.match(/\s*$/)[0];
      touched.push({ unit, text: v });
      unit.nodeValue = lead + unesc(html.replace(/<[^>]*>/g, '')) + trail;
      ours.add(unit);
    } else {
      const els = [];
      serialize(unit, els);
      const used = new Set();
      touched.push({ unit, kids: Array.from(unit.childNodes) });
      const v = unit.textContent;
      const lead = v.match(/^\s*/)[0], trail = v.match(/\s*$/)[0];
      const nodes = rebuild(html, els, used);
      // elements the translation dropped (pictures, line breaks) go at the end rather than vanish
      els.forEach((e, k) => { if (!used.has(k) && !e.contains(document.activeElement) && !nodes.some((n) => n.contains && n.contains(e))) nodes.push(e); });
      if (lead) nodes.unshift(document.createTextNode(lead));
      if (trail) nodes.push(document.createTextNode(trail));
      unit.replaceChildren(...nodes);
    }
    done.add(unit);
  }

  // ---- sending
  function want(units) {
    for (const u of units) {
      if (queued.has(u) || done.has(u)) continue;
      const target = u.nodeType === 3 ? u.parentElement : u;
      if (!target) continue;
      if (!watchMap.has(target)) { watchMap.set(target, []); io.observe(target); }
      watchMap.get(target).push(u);
    }
  }
  function enqueue(u) {
    if (queued.has(u) || done.has(u) || !u.isConnected || inUnit(u)) return;
    queued.add(u);
    queue.push(u);
    if (!flushTimer) flushTimer = setTimeout(flush, 60);
  }
  function flush() {
    flushTimer = 0;
    while (queue.length && inflight < 4) {
      const units = [], q = [];
      let size = 0;
      while (queue.length && units.length < 60 && size < 4500) {
        const u = queue.shift();
        if (!u.isConnected) { queued.delete(u); continue; }
        const s = serialize(u, []);
        if (!s.trim()) { queued.delete(u); continue; }
        units.push(u); q.push(s); size += s.length;
      }
      if (!units.length) break;
      const id = ++seq;
      pending.set(id, units);
      inflight++;
      post({ t: 'tr', id, q, tl: cfg.target });
    }
    bar();
  }

  function got(id, out, lang) {
    const units = pending.get(id);
    pending.delete(id);
    inflight = Math.max(0, inflight - 1);
    if (!units) return;
    if (lang && !srcLang) srcLang = lang;
    if (!on || !Array.isArray(out)) {
      units.forEach((u) => queued.delete(u));
      if (on && !Array.isArray(out)) { failed = true; }
    } else {
      failed = false;
      units.forEach((u, i) => { queued.delete(u); if (typeof out[i] === 'string') apply(u, out[i]); });
      if (mo) mo.takeRecords();
    }
    if (queue.length) flush();
    bar();
  }

  function start() {
    if (on) return;
    on = true; offered = true; closed = false;
    io = io || new IntersectionObserver((entries) => {
      for (const e of entries) {
        if (!e.isIntersecting) continue;
        const list = watchMap.get(e.target) || [];
        watchMap.delete(e.target);
        io.unobserve(e.target);
        list.forEach(enqueue);
      }
    }, { rootMargin: '1200px 0px' });
    const units = [];
    collect(document.body, units);
    want(units);
    // the page's own title too
    if (document.title && LETTER.test(document.title)) titleUnit();
    mo = new MutationObserver((recs) => {
      if (!on) return;
      const add = [];
      for (const r of recs) {
        if (r.type === 'characterData') {
          const n = r.target;
          if (ours.has(n) || !n.parentElement || inUnit(n)) continue;
          if (done.has(n)) { done.delete(n); }
          collect(n, add);
        } else {
          for (const n of r.addedNodes) {
            if (ours.has(n) || (n.nodeType === 1 && n.id === HOST_ID)) continue;
            if (inUnit(n)) continue;
            collect(n, add);
          }
        }
      }
      if (add.length) want(add);
    });
    mo.observe(document.body, { childList: true, subtree: true, characterData: true });
    bar();
  }

  let origTitle = null;
  function titleUnit() {
    origTitle = document.title;
    const id = ++seq;
    const fake = { title: true };
    pending.set(id, [fake]);
    inflight++;
    post({ t: 'tr', id, q: [esc(origTitle)], tl: cfg.target });
  }
  const gotTitle = (html) => { if (on && origTitle != null) document.title = unesc(html.replace(/<[^>]*>/g, '')); };

  function stop() {
    on = false;
    if (mo) { mo.disconnect(); mo = null; }
    if (io) { io.disconnect(); io = null; }
    watchMap.clear();
    queue.length = 0;
    for (let i = touched.length - 1; i >= 0; i--) {
      const t = touched[i];
      if (t.text != null) t.unit.nodeValue = t.text;
      else t.unit.replaceChildren(...t.kids);
      done.delete(t.unit);
    }
    touched.length = 0;
    if (origTitle != null) { document.title = origTitle; origTitle = null; }
    bar();
  }

  // ---- the little bar at the bottom right
  let host = null, sh = null;
  const langName = (c) => {
    try { return new Intl.DisplayNames([cfg.target || 'en'], { type: 'language' }).of(c) || c; } catch (e) { return c; }
  };
  const LANGS = ['en', 'ga', 'fr', 'de', 'es', 'it', 'pt', 'nl', 'pl', 'sv', 'da', 'no', 'fi', 'cs', 'el', 'tr', 'ru', 'uk', 'ar', 'he', 'hi', 'zh-CN', 'zh-TW', 'ja', 'ko', 'th', 'vi', 'id'];
  function bar() {
    if (closed || (!on && !offered)) { if (host) host.remove(); host = null; return; }
    if (!host) {
      host = document.createElement('div');
      host.id = HOST_ID;
      ours.add(host);
      host.style.cssText = 'all:initial;position:fixed;right:14px;bottom:14px;z-index:2147483647';
      sh = host.attachShadow({ mode: 'closed' });
      (document.body || document.documentElement).appendChild(host);
    }
    const busy = on && (inflight > 0 || queue.length > 0);
    const from = srcLang ? langName(srcLang) : (pageLang() ? langName(pageLang()) : '');
    const opts = LANGS.concat(LANGS.includes(cfg.target) ? [] : [cfg.target])
      .map((c) => `<option value="${c}"${c === cfg.target ? ' selected' : ''}>${langName(c)}</option>`).join('');
    const always = srcLang && cfg.always.includes(srcLang);
    sh.innerHTML = `<style>
      :host{color-scheme:dark} select{appearance:none;-webkit-appearance:none;padding-right:9px}
      .b{font:13px/1.3 system-ui,sans-serif;color:#e8eaed;background:#24272e;border:1px solid #3a3f4a;border-radius:10px;
        box-shadow:0 6px 24px rgba(0,0,0,.35);padding:7px 8px 7px 12px;display:flex;gap:8px;align-items:center;max-width:92vw}
      button,select{font:inherit;color:inherit;background:#343844;border:0;border-radius:6px;padding:4px 9px;cursor:pointer}
      button:hover,select:hover{background:#414654} .p{background:#4a7dff;color:#fff} .p:hover{background:#5b8bff}
      .x{background:none;padding:2px 6px;font-size:16px;color:#9aa0a6} .m{color:#9aa0a6;white-space:nowrap}
      .s{width:12px;height:12px;border:2px solid #9aa0a6;border-top-color:transparent;border-radius:50%;animation:r .8s linear infinite}
      @keyframes r{to{transform:rotate(360deg)}}</style>
      <div class="b">${busy ? '<div class="s"></div>' : ''}
      ${on ? `<span class="m">${failed ? 'Could not translate (no connection?) to' : 'Translated' + (from ? ' from ' + from : '') + ' to'}</span>
        <select id="t">${opts}</select><button id="o">Show original</button>
        ${srcLang ? `<button id="a" title="Translate ${langName(srcLang)} pages automatically">${always ? 'Stop auto' : 'Always'}</button>` : ''}`
        : `<span class="m">${from ? 'This page is in ' + from + '.' : 'Translate this page?'}</span>
        <button class="p" id="g">Translate to ${langName(cfg.target)}</button>
        ${pageLang() ? `<button id="n" title="Stop offering for ${langName(pageLang())}">Never</button>` : ''}`}
      <button class="x" id="c" title="Close">×</button></div>`;
    const $ = (i) => sh.getElementById(i);
    if ($('g')) $('g').onclick = () => start();
    if ($('o')) $('o').onclick = () => { stop(); offered = true; bar(); };
    if ($('n')) $('n').onclick = () => { post({ t: 'pref', never: pageLang() }); closed = true; bar(); };
    if ($('a')) $('a').onclick = () => { post({ t: 'pref', [always ? 'unalways' : 'always']: srcLang }); if (always) cfg.always = cfg.always.filter((l) => l !== srcLang); else cfg.always.push(srcLang); bar(); };
    if ($('c')) $('c').onclick = () => { closed = true; bar(); };
    if ($('t')) $('t').onchange = (e) => {
      cfg.target = e.target.value;
      post({ t: 'pref', target: cfg.target });
      stop(); srcLang = ''; start();
    };
  }

  const base = (l) => (l || '').toLowerCase().split(/[-_]/)[0];
  const pageLang = () => base(document.documentElement.getAttribute('lang') || '');

  window.__mbTr = {
    cfg(c) {
      cfg = Object.assign(cfg, c || {});
      const pl = pageLang();
      if (!pl || pl === base(cfg.target) || on) return;
      if (cfg.always.includes(pl)) start();
      else if (!cfg.never.includes(pl)) { offered = true; bar(); }
    },
    got(id, out, lang) {
      const units = pending.get(id);
      if (units && units[0] && units[0].title) {
        pending.delete(id);
        inflight = Math.max(0, inflight - 1);
        if (Array.isArray(out) && typeof out[0] === 'string') gotTitle(out[0]);
        if (lang && !srcLang) srcLang = lang;
        bar();
        return;
      }
      got(id, out, lang);
    },
    toggle() { if (on) { stop(); offered = true; closed = false; bar(); } else start(); },
    state() { return on; },
  };
  const hello = () => post({ t: 'hello', lang: pageLang() });
  if (document.body) hello(); else document.addEventListener('DOMContentLoaded', hello, { once: true });
})();
