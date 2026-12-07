// Login forms on web pages (runs in its own script world "mbpw", so the page cannot see it or post as it).
// The same detection as page-preload.js in the Electron build: what was typed into a login form, which login
// field has the focus, and filling a login / card / address the user picked.
(function () {
  if (!/^https?:$/.test(location.protocol) || window.__mbpw) return;
  const post = (ch, d) => { try { window.webkit.messageHandlers.mbpw.postMessage(JSON.stringify({ ch, d, href: location.href })); } catch (e) { /* gone */ } };
  const isVisible = (el) => !!(el.offsetWidth || el.offsetHeight || el.getClientRects().length);
  // inputs inside open shadow roots count too (Reddit's sign-in fields are web components)
  const deepAll = (root, sel, out = []) => {
    root.querySelectorAll(sel).forEach((e) => out.push(e));
    root.querySelectorAll('*').forEach((e) => { if (e.shadowRoot) deepAll(e.shadowRoot, sel, out); });
    return out;
  };
  const visibleInputs = () => deepAll(document, 'input').filter(isVisible);
  const pwFields = (root) => deepAll(root || document, 'input[type=password]').filter(isVisible);
  const tgt = (e) => (e.composedPath && e.composedPath()[0]) || e.target;
  const textual = (el) => ['text', 'email', 'tel', ''].includes((el.type || 'text').toLowerCase());
  // the first step of a two-step sign-in (Amazon, Google…) has only the email / username field
  const looksLikeUser = (el) => {
    if (!(el instanceof HTMLInputElement) || !textual(el) || el.readOnly || el.disabled) return false;
    const ac = (el.getAttribute('autocomplete') || '').toLowerCase();
    if (/(^|\s)(username|email|webauthn)/.test(ac)) return true;
    const t = (el.type || 'text').toLowerCase(), nm = ((el.name || '') + ' ' + (el.id || '')).toLowerCase();
    if (/search|query|(^|[^a-z])q($|[^a-z])|coupon|promo|newsletter|subscribe|comment|zip|postal|city|first|last/.test(nm)) return false;
    return t === 'email' || /email|e-mail|user(name)?|login|identifier|signin|sign-in|account/.test(nm);
  };
  const userFieldFor = (pw) => {
    const all = visibleInputs();
    for (let k = all.indexOf(pw) - 1; k >= 0; k--) if (textual(all[k])) return all[k];
    return null;
  };
  // a username typed on the first page of a two-step sign-in, for the password on the next one
  let lastUser = '';
  window.addEventListener('change', (e) => { const t = tgt(e); if (looksLikeUser(t) && t.value) lastUser = t.value; }, true);

  function capture(scope) {
    const pws = pwFields(scope).filter((p) => p.value);
    let pw = null;
    if (pws.length === 1) pw = pws[0];
    else if (pws.length === 2 && pws[0].value === pws[1].value) pw = pws[0]; // sign-up: password + confirmation
    else if (pws.length === 3) pw = pws[1];                                   // change password: old, new, confirm
    if (!pw) return;
    const u = userFieldFor(pw);
    post('captured', { username: u && u.value ? u.value : lastUser, password: pw.value });
  }
  window.addEventListener('submit', (e) => capture(e.target instanceof HTMLFormElement ? e.target : document), true);
  window.addEventListener('keydown', (e) => {
    const t = tgt(e);
    if (e.key === 'Enter' && t instanceof HTMLInputElement && t.type === 'password') capture(t.form || document);
  }, true);
  window.addEventListener('click', (e) => {
    const t = tgt(e);
    const b = t && t.closest && t.closest('button, input[type=submit], [role=button]');
    if (b && pwFields(b.form || document).some((p) => p.value)) capture(b.form || document);
  }, true);

  // tell the browser when this page has a visible login field (it then shows the key in the address bar)
  let hadForm = null, formTimer = null;
  const checkForm = () => {
    if (formTimer) return;
    formTimer = setTimeout(() => {
      formTimer = null;
      const has = pwFields(document).length > 0 || visibleInputs().some(looksLikeUser);
      if (has !== hadForm) { hadForm = has; post('form', has); }
    }, 1000);
  };
  const watch = () => {
    checkForm();
    try { new MutationObserver(checkForm).observe(document.documentElement, { childList: true, subtree: true }); } catch (e) { /* ignore */ }
  };
  if (document.readyState === 'loading') window.addEventListener('DOMContentLoaded', watch); else watch();
  window.addEventListener('load', checkForm);
  // a page restored by Back keeps this script: tell the browser about its form again
  window.addEventListener('pageshow', (e) => { if (e.persisted) { hadForm = null; checkForm(); } });

  const rectOf = (el) => { const r = el.getBoundingClientRect(); return { left: r.left, bottom: r.bottom, width: r.width }; };
  let lastField = null;
  window.addEventListener('focusin', (e) => {
    const el = tgt(e);
    checkForm();
    if (!(el instanceof HTMLInputElement) || !isVisible(el)) return;
    if (isCardField(el)) { post('card', rectOf(el)); return; }
    if (isAddressField(el)) { post('addr', rectOf(el)); return; }
    let login = el.type === 'password';
    if (!login && textual(el)) {
      const all = visibleInputs();
      login = all.slice(all.indexOf(el) + 1, all.indexOf(el) + 3).some((n) => n.type === 'password') || looksLikeUser(el);
    }
    if (!login) return;
    lastField = el;
    post('focus', rectOf(el));
  }, true);
  window.addEventListener('focusout', () => post('blur', null), true);

  const setValue = (el, v) => {
    const setter = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(el), 'value').set;
    setter.call(el, v);
    el.dispatchEvent(new Event('input', { bubbles: true, composed: true }));
    el.dispatchEvent(new Event('change', { bubbles: true, composed: true }));
  };
  const isCardField = (el) => {
    const ac = (el.getAttribute('autocomplete') || '').toLowerCase();
    const nm = (el.name || el.id || '').toLowerCase();
    return ac.includes('cc-number') || ac.includes('cc-csc') || ac.includes('cc-exp') ||
      nm.includes('cardnumber') || nm.includes('card_number') || nm.includes('cc-number') || nm.includes('ccnumber') || nm.includes('card-number');
  };
  const isAddressField = (el) => {
    const ac = (el.getAttribute('autocomplete') || '').toLowerCase();
    return ac.includes('street-address') || ac.includes('address-line1') || ac === 'postal-code' || ac.includes('address-level2');
  };
  const fillAc = (ac, val) => {
    const f = document.querySelector(`input[autocomplete="${ac}"]`) || document.querySelector(`input[autocomplete*="${ac}"]`);
    if (f && val) setValue(f, val);
  };

  // the right-click menu wants the selection and the word under the pointer (a web address written as text)
  window.addEventListener('contextmenu', (e) => {
    let word = '';
    try {
      const r = document.caretRangeFromPoint(e.clientX, e.clientY);
      if (r && r.startContainer.nodeType === 3) {
        const t = r.startContainer.textContent, bad = /[\s<>"'`]/;
        let a = r.startOffset, b = a;
        while (a > 0 && !bad.test(t[a - 1])) a--;
        while (b < t.length && !bad.test(t[b])) b++;
        const w = document.createRange();
        w.setStart(r.startContainer, a); w.setEnd(r.startContainer, b);
        const hit = [...w.getClientRects()].some((q) => e.clientX >= q.left - 2 && e.clientX <= q.right + 2 && e.clientY >= q.top - 2 && e.clientY <= q.bottom + 2);
        if (hit) word = t.slice(a, b);
      }
    } catch (err) { /* ignore */ }
    try { window.webkit.messageHandlers.mbctx.postMessage(JSON.stringify({ sel: String(window.getSelection() || '').trim().slice(0, 2000), word })); } catch (err) { /* gone */ }
  }, true);

  window.__mbpw = {
    fill(d) {
      if (!d || typeof d.password !== 'string') return;
      const pws = pwFields(document);
      let pw = null;
      if (lastField && lastField.type === 'password' && lastField.isConnected) pw = lastField;
      else if (lastField && lastField.isConnected) pw = pws.find((p) => lastField.compareDocumentPosition(p) & Node.DOCUMENT_POSITION_FOLLOWING) || null;
      if (!pw) pw = pws[0] || null;
      let user = lastField && lastField.isConnected && textual(lastField) ? lastField : (pw ? userFieldFor(pw) : null);
      if (!user && !pw) user = visibleInputs().find(looksLikeUser) || null;
      if (user && d.username) setValue(user, d.username);
      if (pw) setValue(pw, d.password);
    },
    card(d) {
      if (!d) return;
      fillAc('cc-number', d.number ? d.number.replace(/(\d{4})/g, '$1 ').trim() : '');
      fillAc('cc-name', d.cardName || '');
      fillAc('cc-exp', d.expiry || '');
      const p = (d.expiry || '').split(/[/-]/);
      if (p.length === 2) { fillAc('cc-exp-month', p[0]); fillAc('cc-exp-year', p[1]); }
      fillAc('cc-csc', d.cvv || '');
    },
    addr(d) {
      if (!d) return;
      if (d.fullName) fillAc('name', d.fullName);
      if (d.street) { fillAc('street-address', d.street); fillAc('address-line1', d.street); }
      if (d.street2) fillAc('address-line2', d.street2);
      if (d.city) fillAc('address-level2', d.city);
      if (d.state) fillAc('address-level1', d.state);
      if (d.zip) fillAc('postal-code', d.zip);
      if (d.country) fillAc('country', d.country);
      if (d.phone) fillAc('tel', d.phone);
      if (d.email) fillAc('email', d.email);
    },
  };
})();
