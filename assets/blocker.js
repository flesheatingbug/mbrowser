// Tracker blocker for the Rust ports (GTK4 and Windows), run before the page in every frame.
// It refuses fetch, XHR, beacons and script/img/iframe sources that point at a listed third-party host.
// The Rust side fills in the two arguments at the bottom: sites left alone and blocked hosts (JSON arrays).
//
// Bot checks (Imperva/Incapsula, Akamai, Cloudflare...) look for tampered browser functions, e.g.
// fetch.toString() not saying "[native code]", a `prototype` on fetch, or a wrong name/length; a hit
// gets the visitor blocked (MyGovID: Imperva "Error 15"). So every replacement here is a method
// (no prototype, not constructible, like native functions), carries the original's name and length,
// and Function.prototype.toString reports the original's source for it.
(function (A, H) {
  var hn = location.hostname.replace(/^www\./, '');
  for (var j = 0; j < A.length; j++) { if (hn === A[j] || hn.endsWith('.' + A[j])) return; }
  function bad(u) {
    try {
      var x = new URL(u, location.href);
      if (x.hostname === location.hostname) return false;
      var h = x.hostname;
      for (var i = 0; i < H.length; i++) { if (h === H[i] || h.endsWith('.' + H[i])) return true; }
    } catch (e) {}
    return false;
  }
  var RA = Reflect.apply, DP = Object.defineProperty, GD = Object.getOwnPropertyDescriptor;
  var M = new WeakMap();
  function wrap(orig, fn) {
    M.set(fn, orig);
    try { DP(fn, 'name', { value: orig.name, configurable: true }); DP(fn, 'length', { value: orig.length, configurable: true }); } catch (e) {}
    return fn;
  }
  // Install the masking toString in a window (ours, and same-origin frames, whose own toString could
  // otherwise be borrowed to read our source: iframe.contentWindow.Function.prototype.toString.call(fetch)).
  function mask(w) {
    try {
      var P = w.Function.prototype, n = P.toString;
      if (M.has(n)) return;
      var t = wrap(n, { toString() { return RA(n, M.has(this) ? M.get(this) : this, []); } }.toString);
      var td = GD(P, 'toString');
      DP(P, 'toString', { value: t, writable: td ? td.writable : true, enumerable: false, configurable: td ? td.configurable : true });
    } catch (e) {}
  }
  mask(window);
  [['contentWindow', function (w) { return w; }], ['contentDocument', function (d) { return d && d.defaultView; }]].forEach(function (pw) {
    var d = GD(HTMLIFrameElement.prototype, pw[0]);
    if (!d || !d.get) return;
    var g = d.get;
    DP(HTMLIFrameElement.prototype, pw[0], { get: wrap(g, { get() { var v = RA(g, this, []); var w = v && pw[1](v); if (w) mask(w); return v; } }.get), set: d.set, enumerable: d.enumerable, configurable: true });
  });

  var f = window.fetch;
  if (f) window.fetch = wrap(f, { fetch(a) {
    var u = a && a.url || a;
    if (bad(String(u))) return Promise.reject(new TypeError('Load failed'));
    return RA(f, this, arguments);
  } }.fetch);

  var XP = XMLHttpRequest.prototype, o = XP.open;
  XP.open = wrap(o, { open(m, u) {
    var args = Array.prototype.slice.call(arguments);
    if (bad(String(u))) args[1] = 'about:blank';
    return RA(o, this, args);
  } }.open);

  if (navigator.sendBeacon) {
    var NP = Object.getPrototypeOf(navigator), sb = navigator.sendBeacon;
    var nb = wrap(sb, { sendBeacon(u, d) { return bad(String(u)) ? false : RA(sb, this, arguments); } }.sendBeacon);
    if (GD(NP, 'sendBeacon')) NP.sendBeacon = nb; else navigator.sendBeacon = nb;
  }

  var EP = Element.prototype, sa = EP.setAttribute;
  EP.setAttribute = wrap(sa, { setAttribute(n, v) {
    if ((n === 'src' || n === 'href') && /^(SCRIPT|IMG|IFRAME|LINK)$/.test(this.tagName) && bad(String(v))) return;
    return RA(sa, this, arguments);
  } }.setAttribute);

  [HTMLScriptElement, HTMLImageElement, HTMLIFrameElement].forEach(function (C) {
    var d = GD(C.prototype, 'src');
    if (!d || !d.set) return;
    var st = d.set;
    DP(C.prototype, 'src', { get: d.get, set: wrap(st, { set(v) { if (bad(String(v))) return; RA(st, this, [v]); } }.set), enumerable: d.enumerable, configurable: true });
  });
})(__ALLOW__, __HOSTS__);
