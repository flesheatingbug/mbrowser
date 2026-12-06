// Hides cookie / consent pop-ups. Where a banner has a plain "reject / necessary only" button it is clicked (that refuses
// tracking cookies rather than agreeing to them); what is left is hidden, and a page the banner froze is scrolling again.
(function () {
  if (window.__mbCookieHide) return;
  window.__mbCookieHide = true;
  if (window.top !== window) return;

  var SEL = [
    '#onetrust-consent-sdk', '#onetrust-banner-sdk', '.onetrust-pc-dark-filter',
    '#CybotCookiebotDialog', '#CybotCookiebotDialogBodyUnderlay',
    '#didomi-host', '.didomi-popup-backdrop', '#didomi-notice',
    '.qc-cmp2-container', '#qc-cmp2-container',
    '#truste-consent-track', '#truste-consent-content', '.truste_overlay', '.truste_box_overlay',
    '#usercentrics-root', '#usercentrics-cmp-ui',
    '.osano-cm-window', '.osano-cm-dialog',
    '.cky-consent-container', '.cky-overlay', '#cookie-law-info-bar', '#cookie-law-info-again', '.cli-modal-backdrop',
    '#cmplz-cookiebanner-container', '.cmplz-cookiebanner',
    '#BorlabsCookieBox', '.BorlabsCookie',
    '#termly-code-snippet-support', '[id^="termly-"]',
    '#iubenda-cs-banner', '.iubenda-cs-container',
    '.sp_message_container', '[id^="sp_message_container_"]', '.sp_veil',
    '.klaro', '.cookie-consent', '.cc-window', '.cc-banner', '#cookieconsent', '.cookie-notice-container', '#cookie-notice',
    '#cookiebanner', '#cookie-banner', '#cookieBanner', '.cookie-banner', '.cookie-bar', '#cookie-bar', '#cookiebar',
    '#gdpr-cookie-notice', '.gdpr-cookie-notice', '#gdpr-banner', '.gdpr-banner', '#gdpr-consent', '.gdpr-consent',
    '#consent-banner', '.consent-banner', '#cookie-consent', '#cookie_consent', '#cookies-notice', '.cookies-notice',
    '#moove_gdpr_cookie_info_bar', '.moove-gdpr-cookie-info-bar', '#cookie-consent-banner', '.cookie-consent-banner',
    '#cookiescript_injected', '#cookiescript_injected_wrapper', '#hs-eu-cookie-confirmation', '#cookieChoiceInfo',
    '#data-protection-consent-dialog', '[bundlename=reddit_cookie_banner]', 'reddit-cookie-banner',
    '#sd-cmp', '.fc-consent-root', '.fc-dialog-overlay', '[aria-label="Cookie banner"]', '[aria-label="Cookie consent"]'
  ];
  var css = SEL.join(',') + '{display:none!important;visibility:hidden!important;pointer-events:none!important}' +
    'html.mb-cookie-unlock,html.mb-cookie-unlock body{overflow:auto!important;position:static!important;height:auto!important}';
  var st = document.createElement('style');
  st.textContent = css;
  (document.head || document.documentElement).appendChild(st);

  var REJECT = [
    '#onetrust-reject-all-handler', '.ot-pc-refuse-all-handler', '#onetrust-pc-btn-handler.cookie-setting-link-none',
    '#CybotCookiebotDialogBodyButtonDecline', '#CybotCookiebotDialogBodyLevelButtonLevelOptinAllowallSelection',
    '#didomi-notice-disagree-button', '.didomi-continue-without-agreeing',
    '.qc-cmp2-summary-buttons button[mode="secondary"]',
    '.cky-btn-reject', '.cmplz-deny', '.cmplz-btn.cmplz-deny', '#cookie_action_close_header_reject', '.osano-cm-denyAll',
    '.iubenda-cs-reject-btn', '#iubFooterBtn', '.sp_choice_type_REJECT_ALL', 'button[title="Reject All"]',
    '#data-protection-consent-dialog rpl-modal-card > button.button-secondary',
    '#truste-consent-required', '.fc-cta-do-not-consent', '#BorlabsCookieBox ._brlbs-refuse-btn a', '.cc-deny', '.cc-btn.cc-deny'
  ];
  var WORDS = /^\s*(reject all|reject|decline all|decline|refuse all|refuse|deny all|deny|only (necessary|essential)( cookies)?|reject (optional|non-essential|unnecessary)( cookies)?|necessary( cookies)? only|essential( cookies)? only|use necessary cookies only|continue without accepting|disagree|no thanks|no, thanks)\s*$/i;

  function visible(e) { var r = e.getBoundingClientRect(); return r.width > 0 && r.height > 0; }
  // a "reject" click can make a site reload; if the choice is not remembered the banner would come back and be clicked again, forever.
  // So click at most twice per site in a browsing session; after that the banner is only hidden.
  function clickBudget() {
    try {
      var k = '__mbCookieClicks', n = parseInt(sessionStorage.getItem(k) || '0', 10);
      if (n >= 2) return false;
      sessionStorage.setItem(k, String(n + 1));
    } catch (e) { /* storage unavailable: fall through and click */ }
    return true;
  }
  // buttons inside a banner, including ones inside its web components' shadow roots (Reddit draws its banner that way)
  function buttonsIn(root) {
    var out = [], stack = [root], n = 0;
    while (stack.length && n++ < 400) {
      var r = stack.pop();
      var bs = r.querySelectorAll('button,a[role=button],[role=button]');
      for (var k = 0; k < bs.length; k++) out.push(bs[k]);
      var all = r.querySelectorAll('*');
      for (k = 0; k < all.length; k++) if (all[k].shadowRoot) stack.push(all[k].shadowRoot);
      if (r.shadowRoot) stack.push(r.shadowRoot);
    }
    return out;
  }
  var SELS = SEL.join(',');
  function tryReject() {
    var i, el;
    // a reject button inside a banner we hid is not visible any more, but clicking it still records the choice
    for (i = 0; i < REJECT.length; i++) { try { el = document.querySelector(REJECT[i]); } catch (e) { el = null; } if (el && (visible(el) || el.closest(SELS))) { if (!clickBudget()) return false; el.click(); return true; } }
    var roots = document.querySelectorAll(SELS);
    for (i = 0; i < roots.length; i++) {
      var bs = buttonsIn(roots[i]);
      for (var j = 0; j < bs.length; j++) { var t = (bs[j].innerText || bs[j].textContent || bs[j].getAttribute('aria-label') || '').trim(); if (t.length < 40 && WORDS.test(t)) { if (!clickBudget()) return false; bs[j].click(); return true; } }
    }
    return false;
  }
  function unlock() {
    var de = document.documentElement, b = document.body;
    if (!b) return;
    var cs = getComputedStyle(b), ch = getComputedStyle(de);
    if (cs.overflow === 'hidden' || ch.overflow === 'hidden' || cs.position === 'fixed') {
      // only when one of our hidden banners is what froze it
      if (document.querySelector(SEL.join(','))) de.classList.add('mb-cookie-unlock');
    }
  }

  // when a consent dialog is hidden, the dark / blurred backdrop it put over the page must go too (otherwise the page stays dimmed and untappable)
  function blurred(el) {
    var c = getComputedStyle(el);
    return (c.filter && c.filter.indexOf('blur') >= 0) || (c.backdropFilter && c.backdropFilter.indexOf('blur') >= 0);
  }
  function clearBackdrops() {
    if (!document.body || !document.querySelector(SEL.join(','))) return;
    var vw = window.innerWidth, vh = window.innerHeight, de = document.documentElement, b = document.body, i, el;
    [de, b].forEach(function (e) { if (blurred(e)) { e.style.setProperty('filter', 'none', 'important'); e.style.setProperty('backdrop-filter', 'none', 'important'); } });
    var list = [];
    for (i = 0; i < b.children.length; i++) {
      el = b.children[i]; list.push(el);
      if (blurred(el) && getComputedStyle(el).position === 'static') { el.style.setProperty('filter', 'none', 'important'); }
      for (var j = 0; j < el.children.length && j < 30; j++) list.push(el.children[j]);
    }
    for (i = 0; i < list.length; i++) {
      el = list[i];
      if (el.hasAttribute('data-mb-backdrop') || el.tagName === 'SCRIPT' || el.tagName === 'STYLE') continue;
      var cs = getComputedStyle(el);
      if (cs.position !== 'fixed' && cs.position !== 'absolute') continue;
      var r = el.getBoundingClientRect();
      if (r.width < vw * 0.9 || r.height < vh * 0.9) continue;
      if ((el.innerText || '').trim().length > 3) continue;   // a real page layer has text; a backdrop does not
      el.setAttribute('data-mb-backdrop', '1');
      el.style.setProperty('display', 'none', 'important');
    }
  }

  var tries = 0, clicked = false;
  function tick() {
    if (!clicked) clicked = tryReject();
    unlock();
    try { clearBackdrops(); } catch (e) { /* never break the page */ }
    if (++tries > 40) { clearInterval(iv); }
  }
  var iv = setInterval(tick, 400);
  document.addEventListener('DOMContentLoaded', tick);
})();
