package app.mbrowser

import android.app.DownloadManager
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.drawable.GradientDrawable
import android.net.Uri
import android.graphics.Typeface
import android.os.Build
import android.os.Bundle
import android.text.Editable
import android.text.TextWatcher
import android.view.Gravity
import android.widget.LinearLayout
import android.os.Environment
import android.os.Handler
import android.os.Looper
import android.view.KeyEvent
import android.view.MotionEvent
import android.webkit.JavascriptInterface
import android.view.LayoutInflater
import android.view.View
import android.view.ViewGroup
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.webkit.CookieManager
import android.webkit.URLUtil
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.ImageButton
import android.widget.ImageView
import android.widget.PopupMenu
import android.widget.ProgressBar
import android.widget.TextView
import android.widget.Toast
import androidx.activity.OnBackPressedCallback
import androidx.activity.result.contract.ActivityResultContracts
import androidx.appcompat.app.AlertDialog
import androidx.appcompat.app.AppCompatActivity
import androidx.recyclerview.widget.GridLayoutManager
import androidx.recyclerview.widget.LinearLayoutManager
import androidx.recyclerview.widget.RecyclerView
import androidx.swiperefreshlayout.widget.SwipeRefreshLayout
import androidx.webkit.ProfileStore
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import java.io.ByteArrayInputStream

class MainActivity : BaseActivity() {
    private var lastTouchAt = 0L   // when the page was last touched: a popup opened by a script within seconds of a tap is allowed

    private class Tab(val web: WebView) {
        val scrolls = HashMap<String, Int>()   // how far each page of this tab was scrolled, so Back returns to the same spot
        var restoreUrl = ""; var restoreY = -1
        var external = false            // opened by a link from another app: Back at its first page returns to that app
        var opener: Tab? = null         // the tab whose link opened this one: Back with no history returns there
        var title = ""
        @Volatile var url = ""
        var fresh = false               // the next page loaded is the first one after the speed dial: it starts a new history
        var returnUrl = ""             // the page the Home button left: Back from the speed dial returns to it
        var pending: String? = null     // restored tab: loads when first shown
        var home = true                 // true until something has been loaded: shows the speed dial
        var thumb: Bitmap? = null
        var icon: Bitmap? = null
        var desktop = false
        var readable = false            // looks like an article: the reader button shows
        var readerOn = false            // the reader view is open on this page
        var priv = false                // private tab: no history, thumbnails or syncing
        var isolated = false            // private tab with its own separate cookies and storage
        val blocked = java.util.concurrent.ConcurrentLinkedDeque<String>()   // requests the blocker stopped on this page, newest last
        @Volatile var hiddenCss: String = ""                                   // the element-hiding rules applied on this page
        @Volatile var lastMaster: String? = null  // the last HLS master playlist (better to cast than one quality's chunk list)
        @Volatile var lastMedia: String? = null   // the last stream or media file the page asked for, for casting
        // the site whose page is loading, set from the page request itself on the network thread. tab.url only changes in
        // onPageStarted (main thread), which can come after the new page's first scripts were already requested, so the
        // blocker judged those (the ad scripts at the top of APKMirror) by the previous page and its per-site switch
        @Volatile var netHost: String = ""
        val appOffers = HashSet<String>()  // sites that already got their one "open in app" offer in this tab
        var lastAppLaunch = 0L             // when a link of this tab last opened another app
        var paused = false                 // WebView.onPause() was called because the tab is in the background
        // a payment card being typed on this page, collected from every frame (see CARD_JS); only in memory, never for private tabs
        var cardNumber = ""; var cardHolder = ""; var cardMonth = ""; var cardYear = ""; var cardAt = 0L
        val cardFrames = LinkedHashMap<String, CardFrame>()   // the frames of this page that can be filled, by the id each one made up
        fun clearCard() { cardNumber = ""; cardHolder = ""; cardMonth = ""; cardYear = ""; cardAt = 0L }
    }

    class CardFrame(val origin: String, val proxy: androidx.webkit.JavaScriptReplyProxy)

    // Tells the app when a touch starts on a video, player, slider or scrolled inner list, so pulling down there does not refresh the page.
    private val LOGIN_CAPTURE_JS = """(function(){if(window.__mbLogin)return;window.__mbLogin=1;var last='';
      function grab(){var pw=[].slice.call(document.querySelectorAll('input[type=password]')).filter(function(i){return i.value&&i.offsetParent!==null&&!/cc-|cvc|cvv|csc|card|security.?code/i.test((i.autocomplete||'')+' '+i.name+' '+i.id);})[0];if(!pw)return;
        var ins=[].slice.call((pw.form||document).querySelectorAll('input'));var user='';
        for(var k=ins.indexOf(pw)-1;k>=0;k--){var ty=(ins[k].type||'text').toLowerCase();if(['text','email','tel'].indexOf(ty)>-1&&ins[k].value){user=ins[k].value;break;}}
        var key=user+'\u0000'+pw.value;if(key===last)return;last=key;
        try{mbNative.loginSubmitted(location.href,user,pw.value);}catch(e){}}
      var told='';function seen(){var p=document.querySelector('input[type=password]');if(!p||p.offsetParent===null||told===location.href)return;told=location.href;try{mbNative.loginForm(location.href);}catch(e){}}
      seen();setTimeout(seen,800);setTimeout(seen,2500);document.addEventListener('focusin',function(e){if(e.target&&e.target.tagName==='INPUT')seen();},true);
      try{var mo=new MutationObserver(function(){clearTimeout(window.__mbSeen);window.__mbSeen=setTimeout(seen,400);});mo.observe(document.documentElement,{childList:true,subtree:true});}catch(e){}
      function okField(el){return el&&el.tagName==='INPUT'&&['text','email','tel','password','search',''].indexOf((el.type||'').toLowerCase())>-1&&el.offsetParent!==null;}
      document.addEventListener('focusin',function(e){var el=e.target;if(!okField(el)||(window.__mbIsCard&&window.__mbIsCard(el)))return;
        if(el.type!=='password'&&!document.querySelector('input[type=password]')&&!/user|email|login|account/i.test((el.name||'')+(el.id||'')+(el.autocomplete||'')))return;
        var r=el.getBoundingClientRect(),d=window.devicePixelRatio||1;try{mbNative.loginFocus(location.href,r.left*d,r.top*d,r.bottom*d,r.width*d);}catch(x){}},true);
      document.addEventListener('focusout',function(){clearTimeout(window.__mbBlur);window.__mbBlur=setTimeout(function(){var a=document.activeElement;if(!a||a.tagName!=='INPUT'){try{mbNative.loginBlur();}catch(x){}}},300);},true);
      document.addEventListener('submit',grab,true);
      document.addEventListener('click',function(e){var b=e.target.closest&&e.target.closest('button,input[type=submit]');if(b&&b.type==='submit')grab();},true);
      document.addEventListener('keydown',function(e){if(e.key==='Enter')grab();},true);})();"""
    // Notices a payment card being typed, in every frame: shops mostly show the card fields inside a payment company's iframe
    // (Stripe, Shopify, Adyen, Braintree), often one iframe per field, with the Pay button in the page around it. So each frame
    // only reports the fields it has, and the app puts them together (cardField) and asks when Pay is tapped (cardSubmit).
    // The security code is never read for saving.
    // Filling goes the other way: a tapped card field reports itself over the mbCard channel (a WebView message listener, which can
    // answer one frame, unlike evaluateJavascript), and after a card is picked the frames of that same site are asked which
    // fields they have and get only those.
    private val CARD_JS = """(function(){if(window.__mbCard)return;window.__mbCard=1;
      function hint(el){var l='';try{l=[].map.call(el.labels||[],function(x){return x.textContent;}).join(' ');}catch(e){}
        return [el.getAttribute('autocomplete'),el.name,el.id,el.getAttribute('data-fieldtype'),el.getAttribute('aria-label'),el.placeholder,l].join(' ').toLowerCase();}
      function luhn(n){var s=0;for(var i=0;i<n.length;i++){var d=+n.charAt(n.length-1-i);if(i%2){d*=2;if(d>9)d-=9;}s+=d;}return s%10===0;}
      function kind(el){var ac=(el.getAttribute('autocomplete')||'').toLowerCase(),h=hint(el);
        if(/cc-csc/.test(ac))return 'cvc';
        if(/cc-number/.test(ac))return 'number';if(/cc-exp-month/.test(ac))return 'month';if(/cc-exp-year/.test(ac))return 'year';
        if(/cc-exp/.test(ac))return 'exp';if(/cc-(given-|family-)?name/.test(ac))return /given|family/.test(ac)?'':'name';
        if(/cvc|cvv|csc|security.?code|verification/.test(h))return 'cvc';
        if(/gift|loyalty|coupon|voucher|\bmember/.test(h))return '';
        if(/expir|\bexp\b|(cc|card).?exp|exp[ _.-]?(date|month|mon|year|mm|yy|m|y)\b|valid (thru|until)|mm ?\/ ?(yy|aa|jj)/.test(h)){if(/month/.test(h)&&!/year/.test(h))return 'month';if(/year/.test(h)&&!/month/.test(h))return 'year';return 'exp';}
        if(/card.?holder|name.?on.?card|card.?name|holder.?name/.test(h))return 'name';
        if(/card.?(number|num|no)\b|(cc|credit|debit).?(card)?.?(number|num|no)\b|cardnumber|ccnum/.test(h)||el.name==='number'||el.id==='number')return 'number';
        return '';}
      function read(el){if(!el||(el.tagName!=='INPUT'&&el.tagName!=='SELECT'))return;var v=(el.value||'').trim();if(!v)return;var k=kind(el);if(!k||k==='cvc')return;
        if(k==='number'){v=v.replace(/[ -]/g,'');if(!/^[2-6][0-9]{12,18}${'$'}/.test(v)||!luhn(v))return;}
        else if(k==='month'&&el.tagName==='SELECT'&&!/^[0-9]{1,2}${'$'}/.test(v)){var o=el.options[el.selectedIndex],m=o&&/[0-9]{1,2}/.exec(o.text);if(!m)return;v=m[0];}
        try{mbNative.cardField(k,v);}catch(e){}}
      function target(e){return (e.composedPath&&e.composedPath()[0])||e.target;}
      function on(e){read(target(e));}
      document.addEventListener('input',on,true);document.addEventListener('change',on,true);
      function sent(){[].forEach.call(document.querySelectorAll('input,select'),read);try{mbNative.cardSubmit();}catch(e){}}
      document.addEventListener('submit',sent,true);
      document.addEventListener('click',function(e){var t=target(e);var b=t&&t.closest&&t.closest('button,input[type=submit],input[type=button],[role=button],a');if(!b)return;
        if((b.type==='submit'&&b.form)||/\b(pay|buy|order|purchase|checkout|donate|subscribe|continue|confirm|next|(add|save|use)( \w+)? card)\b/i.test((b.innerText||b.value||b.getAttribute('aria-label')||'').slice(0,80)))sent();},true);
      document.addEventListener('keydown',function(e){var t=target(e);if(e.key==='Enter'&&t&&t.tagName==='INPUT'&&kind(t))sent();},true);
      window.__mbIsCard=isCard;
      var ch=window.mbCard;if(!ch)return;var id=Math.random().toString(36).slice(2)+Date.now().toString(36),near=null,sub=window!==window.top;
      function say(o){o.id=id;try{ch.postMessage(JSON.stringify(o));}catch(e){}}
      function vis(el){return el.getClientRects().length>0&&!el.disabled&&!el.readOnly&&el.type!=='hidden';}
      function all(){var a=[].slice.call(document.querySelectorAll('input,select')),r=near&&near.getRootNode&&near.getRootNode();
        if(r&&r!==document&&r.querySelectorAll)a=a.concat([].slice.call(r.querySelectorAll('input,select')));return a.filter(vis);}
      // a name, date or code field counts only beside a card number, or alone in a frame, so other forms do not bring up the cards
      function isCard(el){var k=kind(el);if(!k)return false;if(k==='number'||/cc-/.test(el.getAttribute('autocomplete')||''))return true;
        near=el;return window!==window.top||all().some(function(x){return kind(x)==='number';});}
      function put(el,v){var d=Object.getOwnPropertyDescriptor((el.tagName==='SELECT'?HTMLSelectElement:HTMLInputElement).prototype,'value');d.set.call(el,v);
        el.dispatchEvent(new Event('input',{bubbles:true,composed:true}));el.dispatchEvent(new Event('change',{bubbles:true,composed:true}));}
      function pick(el,k,c){var o=[].slice.call(el.options),f;
        if(k==='exp')f=o.filter(function(x){var n=(x.text.match(/[0-9]+/g)||[]);return n.length===2&&+n[0]===+c.month&&n[1].slice(-2)===c.year.slice(-2);})[0];
        else if(k==='year')f=o.filter(function(x){return x.text.trim()===c.year||x.text.trim()===c.year.slice(-2)||x.value===c.year||x.value===c.year.slice(-2);})[0];
        else if(k==='month'){var m=+c.month,names=['jan','feb','mar','apr','may','jun','jul','aug','sep','oct','nov','dec'];
          f=o.filter(function(x){var n=/[0-9]+/.exec(x.text);return n&&+n[0]===m;})[0]||o.filter(function(x){return x.text.trim().toLowerCase().indexOf(names[m-1])===0;})[0]||o.filter(function(x){return x.value!==''&&+x.value===m;})[0];}
        if(f)put(el,f.value);}
      function fill(c){all().forEach(function(el){var k=kind(el),h=((el.placeholder||'')+' '+hint(el)).toLowerCase(),v='';
        if(!k||((k==='month'||k==='exp')&&!c.month)||((k==='year'||k==='exp')&&!c.year))return;
        if(el.tagName==='SELECT')return pick(el,k,c);
        if(k==='number')v=c.number;else if(k==='name')v=c.name;else if(k==='cvc')v=c.cvc;else if(k==='month')v=c.month;
        else if(k==='year')v=el.maxLength===2||(/yy/.test(h)&&!/yyyy/.test(h))?c.year.slice(-2):c.year;
        else if(k==='exp')v=el.type==='month'?c.year+'-'+c.month:c.month+'/'+(/yyyy/.test(h)?c.year:c.year.slice(-2));
        if(v)put(el,v);});}
      ch.onmessage=function(e){var m;try{m=JSON.parse(e.data);}catch(x){return;}
        if(m.ask){var have={};all().forEach(function(el){var k=kind(el);if(k)have[k]=1;});say({t:'have',have:Object.keys(have)});}
        else if(m.fill)fill(m.fill);};
      document.addEventListener('focusin',function(e){var el=target(e);if(!el||el.tagName!=='INPUT'||!vis(el)||!isCard(el))return;near=el;
        var r=el.getBoundingClientRect(),d=window.devicePixelRatio||1;say({t:'focus',x:r.left*d,top:r.top*d,bottom:r.bottom*d,w:r.width*d});},true);
      document.addEventListener('focusout',function(){setTimeout(function(){var a=document.activeElement;while(a&&a.shadowRoot&&a.shadowRoot.activeElement)a=a.shadowRoot.activeElement;
        if(!document.hasFocus()||!a||a.tagName!=='INPUT'||!isCard(a))say({t:'blur'});},300);},true);
      say({t:'hi'});})();"""
    // a small cast button floated over the video that is playing
    private val CAST_JS = """(function(){if(window.__mbCast)return;window.__mbCast=1;
var until=0;function wake(){until=Date.now()+3000;tick()}
var b=document.createElement('div');b.setAttribute('aria-label','Cast');
b.style.cssText='position:fixed;z-index:2147483647;display:none;width:40px;height:40px;border-radius:20px;background:rgba(0,0,0,.6);align-items:center;justify-content:center;touch-action:manipulation';
b.innerHTML='<svg width="22" height="22" viewBox="0 0 24 24" fill="#fff"><path d="M21 3H3c-1.1 0-2 .9-2 2v3h2V5h18v14h-7v2h7c1.1 0 2-.9 2-2V5c0-1.1-.9-2-2-2zM1 18v3h3c0-1.66-1.34-3-3-3zm0-4v2c2.76 0 5 2.24 5 5h2c0-3.87-3.13-7-7-7zm0-4v2c4.97 0 9 4.03 9 9h2c0-6.08-4.93-11-11-11z"/></svg>';
b.addEventListener('click',function(e){e.stopPropagation();e.preventDefault();try{mbNative.cast()}catch(x){}},true);
document.documentElement.appendChild(b);
function tick(){var best=null,ba=0;[].forEach.call(document.querySelectorAll('video,audio'),function(v){
 if(v.tagName=='AUDIO'){return}
 var r=v.getBoundingClientRect();if(r.width<160||r.height<90||v.ended)return;
 if(r.bottom<0||r.top>innerHeight||r.right<0||r.left>innerWidth)return;
 var a=r.width*r.height;if(a>ba){ba=a;best=r}});
 if(!best||document.fullscreenElement||Date.now()>until){b.style.display='none';return}
 b.style.display='flex';b.style.top=Math.max(8,best.top+8)+'px';b.style.left=Math.max(8,Math.min(innerWidth-48,best.right-48))+'px'}
setInterval(tick,500);['touchstart','pointerdown','mousemove'].forEach(function(t){addEventListener(t,wake,{passive:true,capture:true})});
document.addEventListener('play',wake,true);document.addEventListener('pause',wake,true);addEventListener('scroll',tick,{passive:true});tick()})()"""
    private val DRAG_GUARD_JS = """(function(){if(window.__mbRef)return;window.__mbRef=1;
      function bad(e){var d=0;for(var n=e;n&&n.nodeType===1&&d<10;n=n.parentElement,d++){var t=n.tagName;
        if(t==='VIDEO'||t==='AUDIO'||t==='CANVAS'||n.draggable)return true;
        var c=(typeof n.className==='string'?n.className:'')+' '+(n.id||'');
        if(/player|drag|slider|carousel|swipe|map|sheet|drawer/i.test(c))return true;
        var cs=getComputedStyle(n);if(cs.touchAction==='none')return true;
        if((cs.overflowY==='auto'||cs.overflowY==='scroll')&&n.scrollHeight>n.clientHeight&&n.scrollTop>0)return true;}
        return false;}
      var last=false;function tell(v){if(v===last)return;last=v;try{mbNative.blockRefresh(v);}catch(x){}}
      document.addEventListener('touchstart',function(e){tell(bad(e.target));},{passive:true,capture:true});
      document.addEventListener('touchend',function(){tell(false);},{passive:true,capture:true});
    })();"""
    // Hides the page's ad elements using the filter lists (asked for in small batches through the bridge).
    // runs before the page's own scripts: empties inline scripts that the filter lists name for this site (uBlock's rmnt),
    // such as APKMirror's anti-ad-blocker, which froze the page on Download when a network ad blocker was in use
    private val DEFUSE_JS = """(function(){try{if(window.__mbDefuse)return;window.__mbDefuse=1;
      var n=JSON.parse(mbNative.defuse(location.hostname)||'[]');if(!n.length)return;
      var rx=n.map(function(s){if(s.length>2&&s.charAt(0)=='/'&&s.charAt(s.length-1)=='/'){try{return new RegExp(s.slice(1,-1));}catch(e){return null;}}return s;}).filter(function(r){return r!==null;});
      function hit(t){for(var i=0;i<rx.length;i++){var r=rx[i];if(typeof r==='string'?t.indexOf(r)>=0:r.test(t))return true;}return false;}
      function chk(s){if(s&&s.tagName==='SCRIPT'&&!s.src&&hit(s.textContent||''))s.textContent='';}
      new MutationObserver(function(ms){for(var i=0;i<ms.length;i++){var a=ms[i].addedNodes;for(var j=0;j<a.length;j++){var x=a[j];
        if(x.nodeType===3)chk(x.parentNode);else if(x.nodeType===1){if(x.tagName==='SCRIPT')chk(x);else if(x.querySelectorAll){var ss=x.querySelectorAll('script');for(var k=0;k<ss.length;k++)chk(ss[k]);}}}}})
        .observe(document,{childList:true,subtree:true});
    }catch(e){}})();"""
    private val HIDE_JS = """(function(){if(window.__mbCos)return;window.__mbCos=1;
      var st=document.createElement('style');(document.head||document.documentElement).appendChild(st);
      var sI={},sC={};
      function run(first){var ids=[],cls=[];var els=document.querySelectorAll('[id],[class]');
        for(var i=0;i<els.length&&i<6000;i++){var e=els[i];if(e.id&&!sI[e.id]){sI[e.id]=1;ids.push(e.id);}
          var c=e.classList;for(var j=0;c&&j<c.length;j++){if(!sC[c[j]]){sC[c[j]]=1;cls.push(c[j]);}}}
        if(!first&&!ids.length&&!cls.length)return;
        try{var css=mbNative.cosmetic(location.hostname,JSON.stringify(ids),JSON.stringify(cls),first?1:0);
          if(css)st.appendChild(document.createTextNode(css));}catch(x){}}
      run(true);var t=null,lastRun=Date.now();
      // feeds (Reddit and others) change all the time while you scroll: rescan rarely and only when the browser is idle, so scrolling stays smooth
      function later(){t=null;var go=function(){lastRun=Date.now();run(false)};
        if(window.requestIdleCallback)requestIdleCallback(go,{timeout:3000});else go();}
      try{new MutationObserver(function(){if(t)return;t=setTimeout(later,Math.max(1500,3000-(Date.now()-lastRun)));}).observe(document.documentElement,{childList:true,subtree:true});}catch(x){}
    })();"""
    private val PRIVATE_PROFILE = "private"
    private val ACTION_CLOSE_PRIVATE = "app.mbrowser.CLOSE_PRIVATE"
    private val NOTICE_ID = 42
    private val MOBILE_FIX = "; wv"
    private val DESKTOP_UA =
        "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36"

    private lateinit var prefs: Prefs
    private lateinit var urlBar: EditText
    private lateinit var progress: ProgressBar
    private lateinit var pillFill: PillProgress
    private lateinit var container: FrameLayout
    private lateinit var swipe: SwipeRefreshLayout
    private lateinit var toTop: View
    private lateinit var stopSpin: Runnable
    private lateinit var switcher: View
    private lateinit var switcherList: RecyclerView
    private lateinit var switcherTitle: TextView
    private lateinit var startPage: StartPage
    private lateinit var siteIcon: ImageView
    private lateinit var btnReader: ImageButton
    private lateinit var btnStar: ImageButton
    private lateinit var tabCount: TextView
    private lateinit var btnReload: ImageButton

    @Volatile private var refreshOutside = false   // the finger went down outside the area chosen for pull-to-refresh
    @Volatile private var refreshBlocked = false   // the finger went down on something the page wants to drag itself
    private var engineOverride: Engine? = null
    private var switcherMode = 0          // 0 tabs, 1 private, 2 other devices, 3 recently closed
    private var switcherQuery = ""
    private val tabs = mutableListOf<Tab>()
    private var current = -1
    private val ui = Handler(Looper.getMainLooper())

    private val picker = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { r ->
        r.data?.getStringExtra("url")?.let { newTab(it) }
    }

    // ---- file upload buttons on web pages: camera, photos and the file browser ----
    private var fileCallback: android.webkit.ValueCallback<Array<android.net.Uri>>? = null
    private var cameraFile: java.io.File? = null
    private var afterCameraPermission: (() -> Unit)? = null

    private val cameraPerm = registerForActivityResult(ActivityResultContracts.RequestPermission()) {
        afterCameraPermission?.invoke(); afterCameraPermission = null
    }
    private val fileResult = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { r ->
        val cb = fileCallback ?: return@registerForActivityResult
        fileCallback = null
        var out: Array<android.net.Uri>? = null
        if (r.resultCode == RESULT_OK) {
            val d = r.data
            out = if (d?.data == null && d?.clipData == null)   // the camera wrote straight into our file
                cameraFile?.takeIf { it.length() > 0 }?.let { arrayOf(androidx.core.content.FileProvider.getUriForFile(this, "$packageName.files", it)) }
            else WebChromeClient.FileChooserParams.parseResult(r.resultCode, d)
        }
        cb.onReceiveValue(out)
    }

    private fun showFileChooser(cb: android.webkit.ValueCallback<Array<android.net.Uri>>, params: WebChromeClient.FileChooserParams): Boolean {
        fileCallback?.onReceiveValue(null)
        fileCallback = cb; cameraFile = null
        val perm = android.Manifest.permission.CAMERA
        fun go() {
            val accept = params.acceptTypes.filter { it.isNotBlank() }.map { it.lowercase() }
            val wantsImage = accept.isEmpty() || accept.any { it.contains("image") || it.contains("*/*") || it == ".jpg" || it == ".jpeg" || it == ".png" }
            val wantsVideo = accept.any { it.contains("video") }
            val cam = androidx.core.content.ContextCompat.checkSelfPermission(this, perm) == android.content.pm.PackageManager.PERMISSION_GRANTED
            val extra = mutableListOf<Intent>()
            try {
                if (cam && wantsImage) {
                    val f = java.io.File(java.io.File(cacheDir, "camera").apply { mkdirs() }, "IMG_" + System.currentTimeMillis() + ".jpg")
                    cameraFile = f
                    val uri = androidx.core.content.FileProvider.getUriForFile(this, "$packageName.files", f)
                    extra += Intent(android.provider.MediaStore.ACTION_IMAGE_CAPTURE).putExtra(android.provider.MediaStore.EXTRA_OUTPUT, uri)
                        .addFlags(Intent.FLAG_GRANT_WRITE_URI_PERMISSION or Intent.FLAG_GRANT_READ_URI_PERMISSION)
                        .also { it.clipData = android.content.ClipData.newRawUri("", uri) }
                }
                if (cam && wantsVideo) extra += Intent(android.provider.MediaStore.ACTION_VIDEO_CAPTURE)
                if (params.isCaptureEnabled && extra.isNotEmpty()) { fileResult.launch(extra[0]); return }
                val chooser = Intent.createChooser(params.createIntent(), params.title ?: "Choose a file")
                if (extra.isNotEmpty()) chooser.putExtra(Intent.EXTRA_INITIAL_INTENTS, extra.toTypedArray())
                fileResult.launch(chooser)
            } catch (e: Exception) {
                fileCallback?.onReceiveValue(null); fileCallback = null
                Toast.makeText(this, "Couldn't open the file chooser", Toast.LENGTH_SHORT).show()
            }
        }
        val declared = try { packageManager.getPackageInfo(packageName, android.content.pm.PackageManager.GET_PERMISSIONS).requestedPermissions?.contains(perm) == true } catch (_: Exception) { false }
        val granted = androidx.core.content.ContextCompat.checkSelfPermission(this, perm) == android.content.pm.PackageManager.PERMISSION_GRANTED
        if (declared && !granted) { afterCameraPermission = { go() }; cameraPerm.launch(perm) } else go()
        return true
    }

    private val voice = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { r ->
        val s = r.data?.getStringArrayListExtra(android.speech.RecognizerIntent.EXTRA_RESULTS)?.firstOrNull()
        if (r.resultCode == RESULT_OK && !s.isNullOrBlank()) { urlBar.setText(s); navigate(s) }
    }
    private val qrScan = registerForActivityResult(com.journeyapps.barcodescanner.ScanContract()) { r ->
        r.contents?.takeIf { it.isNotBlank() }?.let { urlBar.setText(it); navigate(it) }
    }

    private fun startVoice() {
        try {
            voice.launch(Intent(android.speech.RecognizerIntent.ACTION_RECOGNIZE_SPEECH)
                .putExtra(android.speech.RecognizerIntent.EXTRA_LANGUAGE_MODEL, android.speech.RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
                .putExtra(android.speech.RecognizerIntent.EXTRA_PROMPT, "Search or say a web address"))
        } catch (e: Exception) { Toast.makeText(this, "No voice search app found on this phone", Toast.LENGTH_LONG).show() }
    }

    private fun startQr() {
        qrScan.launch(com.journeyapps.barcodescanner.ScanOptions().setBeepEnabled(false).setOrientationLocked(false)
            .setCaptureActivity(PortraitCapture::class.java)
            .setPrompt("Scan a QR code").setDesiredBarcodeFormats(com.journeyapps.barcodescanner.ScanOptions.QR_CODE))
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContentView(R.layout.activity_main)
        prefs = Prefs(this)
        Store.init(this)
        HomeNet.apply(this, prefs)
        setupEdgeToEdge()

        urlBar = findViewById(R.id.urlBar)
        progress = findViewById(R.id.progress)
        pillFill = PillProgress(dp(26).toFloat()).also { it.setColor(tc(R.attr.mbAccent)); findViewById<View>(R.id.addressPill).foreground = it }
        container = findViewById(R.id.container)
        swipe = findViewById(R.id.swipe)
        swipe.setColorSchemeColors(tc(R.attr.mbAccent))
        swipe.setProgressBackgroundColorSchemeColor(tc(R.attr.mbCard))
        // only a web page that is scrolled to its top can be pulled down; the speed dial never refreshes
        stopSpin = Runnable { swipe.isRefreshing = false; refreshBlocked = false }
        swipe.setOnChildScrollUpCallback { _, _ -> val t = cur(); t == null || t.home || t.web.scrollY > 0 || refreshBlocked || refreshOutside }
        swipe.setOnRefreshListener {
            val t = cur()
            if (t != null && !t.home) {
                t.web.reload()
                // a reload that never reports back (stalled renderer, same-document load) must not leave the spinner up
                swipe.removeCallbacks(stopSpin)
                swipe.postDelayed(stopSpin, 6000)
            } else swipe.isRefreshing = false
        }
        toTop = findViewById(R.id.toTop)
        toTop.setOnClickListener { scrollToTop() }
        findViewById<View>(R.id.appLogo).setOnClickListener { showMenu(it) }
        applyLogo()
        switcher = findViewById(R.id.switcher)
        switcherList = findViewById(R.id.switcherList)
        switcherTitle = findViewById(R.id.switcherTitle)
        siteIcon = findViewById(R.id.siteIcon)
        btnReader = findViewById(R.id.btnReader)
        btnReader.setOnClickListener { cur()?.let { toggleReader(it) } }
        btnStar = findViewById(R.id.btnStar)
        tabCount = TextView(this)
        btnReload = findViewById(R.id.btnReload)

        val startRoot = LayoutInflater.from(this).inflate(R.layout.start_page, container, false)
        startPage = StartPage(this, startRoot,
            open = { url, inNew -> if (inNew) newTab(url) else navigate(url) },
            openSettings = { startActivity(Intent(this, SettingsActivity::class.java)) })

        urlBar.setOnEditorActionListener { _, actionId, event ->
            if (actionId == EditorInfo.IME_ACTION_GO ||
                (event != null && event.keyCode == KeyEvent.KEYCODE_ENTER && event.action == KeyEvent.ACTION_DOWN)) {
                navigate(urlBar.text.toString()); true
            } else false
        }
        urlBar.addTextChangedListener(object : TextWatcher {
            override fun beforeTextChanged(a: CharSequence?, b: Int, c: Int, d: Int) {}
            override fun onTextChanged(a: CharSequence?, b: Int, c: Int, d: Int) {}
            override fun afterTextChanged(e: Editable?) { if (urlBar.hasFocus()) { showSuggestions(e?.toString() ?: ""); if (urlBar.text.toString() != (cur()?.url ?: "")) urlPopup?.dismiss() } }
        })
        findViewById<View>(R.id.btnMic).setOnClickListener { startVoice() }
        findViewById<View>(R.id.btnQr).setOnClickListener { startQr() }
        urlBar.setOnFocusChangeListener { _, focused ->
            if (focused) urlBar.post { showUrlPopup() } else urlPopup?.dismiss()
            // while typing the right-hand side offers voice and QR search instead of bookmark and reload
            findViewById<View>(R.id.btnMic).visibility = if (focused) View.VISIBLE else View.GONE
            findViewById<View>(R.id.btnQr).visibility = if (focused) View.VISIBLE else View.GONE
            btnStar.visibility = View.GONE
            btnReload.visibility = if (focused) View.GONE else View.VISIBLE
            updateReaderBtn()
            if (focused) { showEngines(); showSuggestions(""); pullHistoryForSuggestions() } else { engineOverride = null; findViewById<View>(R.id.engineStrip).visibility = View.GONE; findViewById<View>(R.id.suggestScroll).visibility = View.GONE }
        }
        btnReload.setOnClickListener {
            val t = cur()
            if (t != null && !t.home) { if (progress.visibility == View.VISIBLE) t.web.stopLoading() else t.web.reload() }
        }
        btnStar.visibility = View.GONE
        buildBottomBar()

        findViewById<View>(R.id.switcherNew).setOnClickListener { hideSwitcher(); newTab(null, switcherMode == 1) }
        findViewById<View>(R.id.switcherClose).setOnClickListener { hideSwitcher() }
        findViewById<View>(R.id.modeTabs).setOnClickListener { switcherMode = 0; refreshSwitcher() }
        findViewById<View>(R.id.modePrivate).setOnClickListener { switcherMode = 1; refreshSwitcher() }
        findViewById<View>(R.id.modeSynced).setOnClickListener { switcherMode = 2; refreshSwitcher() }
        findViewById<View>(R.id.modeClosed).setOnClickListener { switcherMode = 3; refreshSwitcher() }
        val filter = findViewById<EditText>(R.id.switcherFilter)
        filter.addTextChangedListener(object : TextWatcher {
            override fun beforeTextChanged(a: CharSequence?, b: Int, c: Int, d: Int) {}
            override fun onTextChanged(a: CharSequence?, b: Int, c: Int, d: Int) {}
            override fun afterTextChanged(e: Editable?) { switcherQuery = e?.toString()?.trim()?.lowercase() ?: ""; refreshSwitcher() }
        })
        findViewById<View>(R.id.switcherSearch).setOnClickListener {
            if (filter.visibility == View.VISIBLE) { filter.setText(""); filter.visibility = View.GONE }
            else { filter.visibility = View.VISIBLE; filter.requestFocus() }
        }
        findViewById<View>(R.id.switcherMore).setOnClickListener { v ->
            val m = PopupMenu(this, v)
            m.menu.add(0, 1, 0, "Close all tabs"); m.menu.add(0, 2, 1, "Close private tabs"); m.menu.add(0, 3, 2, "Clear recently closed")
            m.setOnMenuItemClickListener {
                when (it.itemId) {
                    1 -> closeAllTabs()
                    2 -> closePrivateTabs()
                    3 -> sessionPrefs().edit().remove("closed").apply()
                }
                refreshSwitcher(); true
            }
            m.show()
        }

        onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
            override fun handleOnBackPressed() {
                val t = cur()
                when {
                    customView != null -> exitFullScreen()
                    urlPopup != null -> urlPopup?.dismiss()
                    switcher.visibility == View.VISIBLE -> hideSwitcher()
                    findViewById<View>(R.id.findBar).visibility == View.VISIBLE -> closeFind()
                    t != null && t.readerOn -> toggleReader(t)
                    t != null && t.home && startPage.up() -> Unit
                    t != null && t.home && returnFromHome(t) -> Unit
                    t != null && !t.home && t.web.canGoBack() -> webBack(t)
                    t != null && closeToOpener(t) -> Unit
                    t != null && t.external && !t.home && tabs.size == 1 -> { t.external = false; moveTaskToBack(true) }
                    t != null && !t.home -> { leaveToHome(t); render() }
                    tabs.size > 1 -> closeTab(current)
                    else -> { isEnabled = false; onBackPressedDispatcher.onBackPressed() }
                }
            }
        })

        val privUrls = savedInstanceState?.getStringArrayList("privUrls")
        if (privUrls.isNullOrEmpty()) cleanupPrivate()   // drop private storage left over if the app was killed with private tabs open
        if (!restoreTabs()) newTab(null)
        restorePrivate(savedInstanceState)
        handleIntent(intent)
        if (Build.VERSION.SDK_INT >= 33 && prefs.firstRunDone && !sessionPrefs().getBoolean("askedNotif", false) &&
            checkSelfPermission(android.Manifest.permission.POST_NOTIFICATIONS) != android.content.pm.PackageManager.PERMISSION_GRANTED) {
            sessionPrefs().edit().putBoolean("askedNotif", true).apply()
            requestPermissions(arrayOf(android.Manifest.permission.POST_NOTIFICATIONS), 8)
        }
        if (!prefs.firstRunDone) {
            prefs.firstRunDone = true
            startActivity(Intent(this, WelcomeActivity::class.java))
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handleIntent(intent)
    }

    private fun handleIntent(i: Intent?) {
        val data = i?.data
        if (i?.action == Intent.ACTION_VIEW && data != null) {
            // a link from another app: use the empty start tab instead of leaving a blank speed dial behind it
            val c = cur()
            // the app a page just sent us to handed the same page back (or Android's "open with" picked this browser): stay on it, do not reload it
            if (c != null && !c.home && System.currentTimeMillis() - c.lastAppLaunch < 15000 &&
                data.toString().substringBefore('#').trimEnd('/') == c.url.substringBefore('#').trimEnd('/')) return
            val t = if (c != null && c.home && c.url.isEmpty() && !c.priv && c.pending == null) { navigate(data.toString()); c } else newTab(data.toString())
            t.external = true
        }
        // "Search" from another app (the Claude app's web search, the share/selection menus): look the text up with the default engine
        if (i?.action == Intent.ACTION_WEB_SEARCH || i?.action == Intent.ACTION_SEARCH) {
            val q = (i.getStringExtra(android.app.SearchManager.QUERY) ?: "").trim()
            if (q.isNotEmpty()) newTab(q)   // newTab runs it through the address-bar logic: a link opens, text is searched
        }
        if (i?.action == ACTION_CLOSE_PRIVATE) closePrivateTabs()
        if (i?.action == Updater.ACTION_UPDATE) Updater.checkAndPrompt(this, true)
    }

    // ---------- search engine strip under the address bar ----------
    private fun showEngines() {
        val strip = findViewById<View>(R.id.engineStrip)
        val row = findViewById<LinearLayout>(R.id.engineRow)
        row.removeAllViews()
        val defId = Settings.defaultEngine().id
        val engines = Settings.engines().sortedBy { if (it.id == defId) 0 else 1 }
        row.isBaselineAligned = false
        if (engines.size < 2) { strip.visibility = View.GONE; return }
        val chosen = engineOverride ?: Settings.defaultEngine()
        val d = resources.displayMetrics.density
        for (e in engines) {
            val tv = TextView(this)
            val host = Thumbs.hostOf(e.url.replace("%s", "x"))
            val ic = Thumbs.icon(this, host)
            if (ic != null) {
                val dr = android.graphics.drawable.BitmapDrawable(resources, ic)
                tv.setCompoundDrawablesWithIntrinsicBounds(null, dr, null, null)
                tv.setPadding(0, (12 * d).toInt(), 0, 0)
                dr.setBounds(0, 0, (24 * d).toInt(), (24 * d).toInt())
                tv.setCompoundDrawables(null, dr, null, null)
            } else {
                tv.text = e.name.take(1).uppercase()
                fetchEngineIcon(host)
            }
            tv.gravity = Gravity.CENTER
            tv.textSize = 18f
            tv.typeface = Typeface.DEFAULT_BOLD
            tv.setTextColor(tc(R.attr.mbText))
            val bg = GradientDrawable()
            bg.shape = GradientDrawable.OVAL
            bg.setColor(tc(R.attr.mbCard))
            if (e.id == chosen.id) bg.setStroke((3 * d).toInt(), tc(R.attr.mbAccent))
            tv.background = bg
            tv.contentDescription = "Search with ${e.name}"
            val lp = LinearLayout.LayoutParams((48 * d).toInt(), (48 * d).toInt())
            lp.marginEnd = (10 * d).toInt()
            tv.setOnClickListener {
                engineOverride = e
                if (prefs.rememberEngine) Settings.setDefaultEngine(e.id)
                urlBar.hint = "Search with ${e.name}"
                showEngines()
                val text = urlBar.text.toString().trim()
                if (text.isNotEmpty() && !text.contains("://") && (text.contains(' ') || !text.contains('.'))) navigate(text)
            }
            row.addView(tv, lp)
        }
        strip.visibility = View.VISIBLE
    }

    private val iconFetching = HashSet<String>()
    /** Downloads an engine's own favicon once (straight from its site) and redraws the strip. */
    private fun fetchEngineIcon(host: String) {
        if (host.isEmpty() || !iconFetching.add(host)) return
        Thread {
            var bmp: Bitmap? = null
            for (path in listOf("/apple-touch-icon.png", "/favicon.ico")) {
                try {
                    val c = java.net.URL("https://$host$path").openConnection() as java.net.HttpURLConnection
                    c.connectTimeout = 5000; c.readTimeout = 5000; c.instanceFollowRedirects = true
                    c.setRequestProperty("User-Agent", "Mozilla/5.0")
                    if (c.responseCode in 200..299) bmp = android.graphics.BitmapFactory.decodeStream(c.inputStream)
                    c.disconnect()
                } catch (_: Exception) { }
                if (bmp != null) break
            }
            val b = bmp
            if (b != null) { Thumbs.saveIcon(applicationContext, host, b); ui.post { if (urlBar.hasFocus()) showEngines() } }
        }.start()
    }

    private var lastFocusSync = 0L

    /** Fetch what your other devices visited, so the suggestions include it (at most every two minutes). */
    private fun pullHistoryForSuggestions() {
        if (!prefs.syncConfigured || !prefs.syncHistory || System.currentTimeMillis() - lastFocusSync < 120_000) return
        lastFocusSync = System.currentTimeMillis()
        val open = tabs.filter { !it.home && !it.priv }.map { it.url to it.title }
        Sync.runAsync(this, { open }) { _ -> ui.post { if (urlBar.hasFocus()) showSuggestions(urlBar.text.toString()) } }
    }

    // ---------- predictive suggestions from bookmarks and history ----------
    private fun showSuggestions(q0: String) {
        val scroll = findViewById<View>(R.id.suggestScroll)
        val list = findViewById<LinearLayout>(R.id.suggestList)
        val q = q0.trim().lowercase()
        class Hit(val url: String, val title: String, var score: Int, val star: Boolean)
        val hits = LinkedHashMap<String, Hit>()
        fun bare(u: String) = u.removePrefix("https://").removePrefix("http://").removePrefix("www.")
        fun consider(url: String, title: String, star: Boolean, recency: Int) {
            val b = bare(url).lowercase(); val t = title.lowercase()
            val score = when {
                b.startsWith(q) -> 100
                b.contains(q) -> 60
                t.startsWith(q) -> 50
                t.contains(q) -> 40
                else -> return
            } + (if (star) 25 else 0) + recency
            val key = bare(url).trimEnd('/')
            val h = hits[key]
            if (h == null) hits[key] = Hit(url, title, score, star) else h.score += 4   // visited again: more likely
        }
        if (q.isNotEmpty()) {
            Store.bookmarkList().filter { !it.deleted }.forEach { consider(it.url, it.title, true, 0) }
            Store.historyList().take(8000).forEachIndexed { i, v -> consider(v.url, v.title, false, if (i < 100) 10 else 0) }
        }
        val top = if (q.isEmpty()) emptyList() else hits.values.sortedByDescending { it.score }.take(6)
        list.removeAllViews()
        if (top.isEmpty()) { scroll.visibility = View.GONE; return }
        val d = resources.displayMetrics.density
        for (h in top) {
            val row = LinearLayout(this)
            row.orientation = LinearLayout.VERTICAL
            row.setPadding((16 * d).toInt(), (10 * d).toInt(), (16 * d).toInt(), (10 * d).toInt())
            row.setBackgroundResource(android.R.drawable.list_selector_background)
            val t1 = TextView(this); t1.text = (if (h.star) "★ " else "") + h.title.ifBlank { bare(h.url) }
            t1.setTextColor(tc(R.attr.mbText)); t1.textSize = 16f; t1.maxLines = 1; t1.ellipsize = android.text.TextUtils.TruncateAt.END
            val t2 = TextView(this); t2.text = bare(h.url)
            t2.setTextColor(tc(R.attr.mbMuted)); t2.textSize = 13f; t2.maxLines = 1; t2.ellipsize = android.text.TextUtils.TruncateAt.END
            row.addView(t1); row.addView(t2)
            row.setOnClickListener { navigate(h.url) }
            row.setOnLongClickListener {
                val keys = Store.historyList().filter { bare(it.url).trimEnd('/') == bare(h.url).trimEnd('/') }.map { Store.visitKey(it) }.toSet()
                if (keys.isEmpty()) { Toast.makeText(this, "Bookmarks aren't removed from here", Toast.LENGTH_SHORT).show() }
                else androidx.appcompat.app.AlertDialog.Builder(this)
                    .setTitle("Remove from suggestions?")
                    .setMessage(bare(h.url) + "\n\nThis deletes its history entries. They stay in the bin for 30 days.")
                    .setPositiveButton("Remove") { _, _ -> Store.removeVisits(keys); showSuggestions(urlBar.text.toString()) }
                    .setNegativeButton("Cancel", null).show()
                true
            }
            list.addView(row, LinearLayout.LayoutParams(-1, -2))
        }
        scroll.visibility = View.VISIBLE
    }

    // ---------- private tab notification ----------
    private fun updatePrivateNotice() {
        val n = tabs.count { it.priv }
        val nm = getSystemService(NOTIFICATION_SERVICE) as android.app.NotificationManager
        if (n == 0) { nm.cancel(NOTICE_ID); return }
        if (Build.VERSION.SDK_INT >= 33 &&
            checkSelfPermission(android.Manifest.permission.POST_NOTIFICATIONS) != android.content.pm.PackageManager.PERMISSION_GRANTED) {
            requestPermissions(arrayOf(android.Manifest.permission.POST_NOTIFICATIONS), 7); return
        }
        nm.createNotificationChannel(android.app.NotificationChannel("private", "Private tabs", android.app.NotificationManager.IMPORTANCE_LOW))
        val open = android.app.PendingIntent.getActivity(this, 0,
            Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
            android.app.PendingIntent.FLAG_IMMUTABLE or android.app.PendingIntent.FLAG_UPDATE_CURRENT)
        val close = android.app.PendingIntent.getActivity(this, 1,
            Intent(this, MainActivity::class.java).setAction(ACTION_CLOSE_PRIVATE).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
            android.app.PendingIntent.FLAG_IMMUTABLE or android.app.PendingIntent.FLAG_UPDATE_CURRENT)
        val b = android.app.Notification.Builder(this, "private")
            .setSmallIcon(R.drawable.ic_stat_m)
            .setContentTitle(if (n == 1) "1 private tab open" else "$n private tabs open")
            .setContentText("Tap to return, or close them all")
            .setContentIntent(open)
            .setOngoing(true)
            .addAction(android.app.Notification.Action.Builder(null, "Close private tabs", close).build())
        nm.notify(NOTICE_ID, b.build())
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        if (requestCode == 7) updatePrivateNotice()
    }

    private fun closePrivateTabs() {
        if (tabs.none { it.priv }) return
        val keep = cur()?.takeIf { !it.priv }   // stay on the tab you were on if it is a normal one
        tabs.filter { it.priv }.forEach { (it.web.parent as? ViewGroup)?.removeView(it.web); it.web.destroy() }
        tabs.removeAll { it.priv }
        if (tabs.isEmpty()) newTab(null)
        current = keep?.let { tabs.indexOf(it) }?.takeIf { it >= 0 } ?: (tabs.size - 1)
        hideSwitcher(); setBars(true); render(); cleanupPrivate(); updatePrivateNotice()
    }



    override fun onStart() {
        super.onStart()
        applyWebSettings()
        render()
        if (prefs.autoSync) syncNow(false)
        if (prefs.updateAuto && prefs.firstRunDone && System.currentTimeMillis() - prefs.updateLast > 6 * 3600_000L) Updater.checkAndPrompt(this, false)
    }

    // ---------- remember open tabs across restarts and updates ----------
    private fun sessionPrefs() = getSharedPreferences("session", MODE_PRIVATE)

    private fun saveTabs() {
        if (tabs.isEmpty()) return
        val a = org.json.JSONArray()
        var idx = 0
        tabs.forEachIndexed { i, t ->
            if (t.priv) return@forEachIndexed
            if (i == current) idx = a.length()
            a.put(org.json.JSONObject().put("url", if (t.home) "" else t.url).put("title", t.title).put("desktop", t.desktop))
        }
        sessionPrefs().edit().putString("tabs", a.toString()).putInt("current", idx).apply()
    }

    // Private tabs are never written to disk. The system keeps this bundle in memory for as long as the app stays in your recent apps,
    // so they survive the app being cleared from memory in the background, and are gone once you swipe the app away.
    override fun onSaveInstanceState(out: Bundle) {
        super.onSaveInstanceState(out)
        val priv = tabs.filter { it.priv && !it.home }
        if (priv.isEmpty()) return
        out.putStringArrayList("privUrls", ArrayList(priv.map { it.url }))
        out.putStringArrayList("privTitles", ArrayList(priv.map { it.title }))
        val c = cur()
        out.putInt("privCur", if (c != null && c.priv && !c.home) priv.indexOf(c) else -1)
    }

    private fun restorePrivate(b: Bundle?) {
        val urls = b?.getStringArrayList("privUrls") ?: return
        val titles = b.getStringArrayList("privTitles") ?: arrayListOf()
        val normal = current
        val made = ArrayList<Tab>()
        urls.forEachIndexed { i, u ->
            if (u.isEmpty()) return@forEachIndexed
            val t = newTab(null, true)
            t.home = false; t.url = u; t.title = titles.getOrElse(i) { "" }; t.pending = u
            made.add(t)
        }
        if (made.isEmpty()) return
        if (!prefs.lazyTabs) made.forEach { t -> t.pending?.let { p -> t.pending = null; t.web.loadUrl(p) } }
        val pc = b.getInt("privCur", -1)
        if (pc in made.indices) switchTo(tabs.indexOf(made[pc])) else switchTo(normal)
    }

    private fun restoreTabs(): Boolean {
        val raw = sessionPrefs().getString("tabs", null) ?: return false
        val a = try { org.json.JSONArray(raw) } catch (_: Exception) { return false }
        if (a.length() == 0) return false
        for (i in 0 until minOf(a.length(), 40)) {
            val o = a.optJSONObject(i) ?: continue
            val t = newTab(null)
            val u = o.optString("url")
            if (u.isNotEmpty()) { t.home = false; t.url = u; t.title = o.optString("title"); t.pending = u }
        }
        if (!prefs.lazyTabs) tabs.forEach { t -> t.pending?.let { p -> t.pending = null; t.web.loadUrl(p) } }
        switchTo(sessionPrefs().getInt("current", 0))
        return true
    }

    override fun onPause() {
        loginPopup?.dismiss()
        saveTabs()
        // a page is playing audio: keep it going while the screen is off or another app is in front
        if ((getSystemService(AUDIO_SERVICE) as android.media.AudioManager).isMusicActive) PlaybackService.start(this)
        super.onPause()
    }

    override fun onStop() {
        saveTabs()
        super.onStop()
        if (prefs.autoSync) syncNow(false)
    }

    override fun onDestroy() {
        caster?.release()
        (getSystemService(NOTIFICATION_SERVICE) as android.app.NotificationManager).cancel(NOTICE_ID)
        tabs.forEach { it.web.destroy() }
        super.onDestroy()
    }

    // ---------- tabs ----------
    private fun cur(): Tab? = tabs.getOrNull(current)

    /** Guesses what kind of resource a request is (the filter rules often depend on it); 0 when unknown. */
    private fun requestType(r: WebResourceRequest): Int {
        val ext = (r.url.path ?: "").lowercase().substringAfterLast('.', "")
        return when {
            ext == "js" || ext == "mjs" -> AdBlock.T_SCRIPT
            ext in setOf("png", "jpg", "jpeg", "gif", "webp", "svg", "ico", "avif", "bmp") -> AdBlock.T_IMAGE
            ext == "css" -> AdBlock.T_STYLE
            ext in setOf("woff", "woff2", "ttf", "otf") -> AdBlock.T_FONT
            ext in setOf("mp4", "webm", "mp3", "m4a", "ogg", "m3u8", "ts") -> AdBlock.T_MEDIA
            else -> {
                val acc = r.requestHeaders["Accept"] ?: ""
                when {
                    acc.contains("text/html") -> AdBlock.T_SUBDOC
                    acc.startsWith("image/") -> AdBlock.T_IMAGE
                    acc.contains("text/css") -> AdBlock.T_STYLE
                    r.requestHeaders["X-Requested-With"] == "XMLHttpRequest" -> AdBlock.T_XHR
                    else -> 0
                }
            }
        }
    }

    private fun applyWebSettings() {
        swipe.isEnabled = prefs.pullRefresh
        for (t in tabs) {
            t.web.settings.textZoom = prefs.textZoom
            applyAutofillPolicy(t.web)
        }
    }

    /** "This browser only" keeps Android's autofill services (Bitwarden, Google...) out of pages; the other modes let them in. */
    private fun applyAutofillPolicy(w: WebView) {
        val own = prefs.passwordMode == "builtin"
        // Chromium's WebView starts autofill sessions itself and ignores the view flag, so the page setting has to be off too
        @Suppress("DEPRECATION") w.settings.saveFormData = !own
        if (Build.VERSION.SDK_INT < 26) return
        val flag = if (own) View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS else View.IMPORTANT_FOR_AUTOFILL_AUTO
        w.importantForAutofill = flag
        (w.parent as? View)?.importantForAutofill = flag
        if (own) try { getSystemService(android.view.autofill.AutofillManager::class.java)?.cancel() } catch (_: Throwable) { }
    }

    private fun applyUa(tab: Tab) {
        val s = tab.web.settings
        // WebView adds "X-Requested-With: app.mbrowser" to every request; Google uses it to spot embedded browsers. Send nothing.
        try {
            if (androidx.webkit.WebViewFeature.isFeatureSupported(androidx.webkit.WebViewFeature.REQUESTED_WITH_HEADER_ALLOW_LIST))
                androidx.webkit.WebSettingsCompat.setRequestedWithHeaderOriginAllowList(s, emptySet())
        } catch (_: Exception) { }
        if (tab.desktop) {
            s.userAgentString = UserAgents.desktop(prefs.uaMode)
            s.useWideViewPort = true
            s.loadWithOverviewMode = true
        } else {
            // drop the "; wv" marker so sites (Google sign-in in particular) are less likely to treat this as an embedded view
            s.userAgentString = UserAgents.mobile(prefs.uaMode, WebSettingsDefault.mobile(this))
            s.useWideViewPort = true
            s.loadWithOverviewMode = true
        }
    }

    private var urlPopup: android.widget.PopupWindow? = null
    /** Selecting the address bar offers Copy URL (and Share) for the page that is open. Not a PopupMenu: that one is modal,
     *  so the first tap on the keyboard only closed the menu and the first letter you typed was lost. */
    private fun showUrlPopup() {
        val t = cur() ?: return
        val url = t.url
        if (t.home || url.isEmpty() || !urlBar.hasFocus()) return
        urlPopup?.dismiss()
        val d = resources.displayMetrics.density
        fun px(v: Int) = (v * d).toInt()
        val col = LinearLayout(this); col.orientation = LinearLayout.VERTICAL
        val bg = GradientDrawable(); bg.cornerRadius = px(10).toFloat(); bg.setColor(tc(R.attr.mbCard)); bg.setStroke(px(1), tc(R.attr.mbLine))
        col.background = bg
        val pop = android.widget.PopupWindow(col, px(200), ViewGroup.LayoutParams.WRAP_CONTENT, false)   // not focusable: the keyboard keeps working
        fun row(label: String, run: () -> Unit) {
            val v = TextView(this); v.text = label; v.textSize = 16f; v.setTextColor(tc(R.attr.mbText))
            v.setPadding(px(16), px(12), px(16), px(12))
            val tv = android.util.TypedValue(); theme.resolveAttribute(android.R.attr.selectableItemBackground, tv, true); v.setBackgroundResource(tv.resourceId)
            v.setOnClickListener { pop.dismiss(); run() }
            col.addView(v, LinearLayout.LayoutParams(-1, -2))
        }
        row("Copy URL") { copyText("url", url) }
        row("Share URL") { startActivity(Intent.createChooser(Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, url), "Share URL")) }
        pop.isOutsideTouchable = true
        pop.elevation = px(8).toFloat()
        pop.setOnDismissListener { if (urlPopup === pop) urlPopup = null }
        urlPopup = pop
        try { pop.showAsDropDown(urlBar) } catch (_: Exception) { urlPopup = null }
    }

    private fun copyText(label: String, text: String) {
        (getSystemService(CLIPBOARD_SERVICE) as android.content.ClipboardManager).setPrimaryClip(android.content.ClipData.newPlainText(label, text))
        Toast.makeText(this, "Copied", Toast.LENGTH_SHORT).show()
    }

    private fun linkMenu(tab: Tab, link: String?, text: String?, img: String?) {
        val labels = ArrayList<String>(); val acts = ArrayList<() -> Unit>()
        fun add(l: String, a: () -> Unit) { labels.add(l); acts.add(a) }
        if (!link.isNullOrEmpty()) {
            add("Open in new tab") { newTab(link, tab.priv, from = tab) }
            add("Open in background tab") { newTab(link, tab.priv, true, tab); Toast.makeText(this, "Opened in background", Toast.LENGTH_SHORT).show() }
            if (!tab.priv) add("Open in private tab") { newTab(link, true) }
            add("Copy link address") { copyText("link", link) }
            val t = text?.trim().orEmpty()
            if (t.isNotEmpty()) add("Copy link text") { copyText("text", t) }
            add("Share link") { startActivity(Intent.createChooser(Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, link), "Share")) }
        }
        if (!img.isNullOrEmpty() && img.startsWith("http")) {
            add("Open image in new tab") { newTab(img, tab.priv, from = tab) }
            add("Copy image address") { copyText("image", img) }
            add("Download image") {
                try {
                    val req = DownloadManager.Request(Uri.parse(img))
                    CookieManager.getInstance().getCookie(img)?.let { req.addRequestHeader("Cookie", it) }
                    req.setNotificationVisibility(DownloadManager.Request.VISIBILITY_VISIBLE_NOTIFY_COMPLETED)
                    req.setDestinationInExternalPublicDir(Environment.DIRECTORY_DOWNLOADS, URLUtil.guessFileName(img, null, null))
                    Downloads.add(this, (getSystemService(DOWNLOAD_SERVICE) as DownloadManager).enqueue(req))
                    Toast.makeText(this, "Downloading…", Toast.LENGTH_SHORT).show()
                } catch (e: Exception) { Toast.makeText(this, "Download failed: ${e.message}", Toast.LENGTH_LONG).show() }
            }
        }
        if (labels.isEmpty()) return
        val shown = (link ?: img ?: "").let { if (it.length > 70) it.take(67) + "…" else it }
        androidx.appcompat.app.AlertDialog.Builder(this).setTitle(shown)
            .setItems(labels.toTypedArray()) { _, i -> acts[i]() }.show()
    }

    // ---- hide the top and bottom bars while reading, like most mobile browsers ----
    private var barsHidden = false
    private var scrollAcc = 0
    private var barsToggledAt = 0L
    private var lastScrollAt = 0L

    // ---- casting ----
    private var caster: Caster? = null

    private fun castAction(tab: Tab) {
        val c = caster ?: Caster(this).also { caster = it }
        if (!c.available) { Toast.makeText(this, "Casting needs Google Play Services", Toast.LENGTH_LONG).show(); return }
        // sites that allow one viewer per stream would refuse the TV while this page is still playing it
        c.onStart = { m ->
            if (m.live) {
                // only the picture goes black; the page itself stays usable. The player is stopped so one-viewer sites see just the TV.
                tab.web.evaluateJavascript(
                    "(function(){try{if(!window.__mbHold){window.__mbHold=1;HTMLMediaElement.prototype.play=function(){return Promise.reject(new DOMException('Casting','NotAllowedError'))};}" +
                    "document.querySelectorAll('video,audio').forEach(function(m){try{m.pause();m.removeAttribute('src');m.srcObject=null;m.load();m.style.setProperty('visibility','hidden','important')}catch(e){}})}catch(e){}})()", null)
            }
        }
        fun cast() {
            tab.web.evaluateJavascript(
                "(function(){var e=[].slice.call(document.querySelectorAll('video,audio'));var p=e.filter(function(x){return !x.paused&&!x.ended})[0]||e[0];" +
                "if(!p)return '';return JSON.stringify({s:p.currentSrc||p.src||'',t:p.currentTime||0,l:!isFinite(p.duration),v:p.tagName=='VIDEO',n:document.title});})()") { raw ->
                var url = ""; var pos = 0L; var live = false; var video = true; var title = tab.title
                try {
                    val s = org.json.JSONTokener(raw ?: "").nextValue() as? String
                    if (!s.isNullOrEmpty()) {
                        val o = org.json.JSONObject(s)
                        url = o.optString("s"); pos = (o.optDouble("t", 0.0) * 1000).toLong(); live = o.optBoolean("l"); video = o.optBoolean("v", true)
                        title = o.optString("n").ifBlank { title }
                    }
                } catch (_: Exception) { /* fall back to the last stream the page asked for */ }
                if (url.isEmpty() || url.startsWith("blob:")) { url = tab.lastMaster ?: tab.lastMedia ?: ""; if (url.isNotEmpty() && !Caster.looksLikeMedia(url)) url = "" ; if (tab.lastMedia != null || tab.lastMaster != null) { pos = 0; live = url.contains(".m3u8", true) } }
                if (url.isEmpty() || !(url.startsWith("http://") || url.startsWith("https://"))) {
                    Toast.makeText(this, "Nothing castable here. Start the video or audio first. Sites with protected content can't be cast; use Cast screen in Android's quick settings instead.", Toast.LENGTH_LONG).show(); return@evaluateJavascript
                }
                url = Caster.clean(url)
                c.send(Caster.Media(url, title.ifBlank { Thumbs.hostOf(tab.url) }, Caster.typeFor(url, video), pos, live, tab.url, tab.web.settings.userAgentString ?: ""))
                // the phone stops playing it, the TV takes over
                tab.web.evaluateJavascript("document.querySelectorAll('video,audio').forEach(function(m){try{m.pause();m.removeAttribute('src');m.srcObject=null;m.load()}catch(e){}})", null)
            }
        }
        if (c.connected) {
            androidx.appcompat.app.AlertDialog.Builder(this).setTitle("Casting to " + c.deviceName)
                .setItems(arrayOf("Cast this page's media", "Stop casting", "Show what was sent")) { _, w ->
                    when (w) {
                        0 -> cast()
                        1 -> c.stop()
                        else -> {
                            val l = c.last
                            androidx.appcompat.app.AlertDialog.Builder(this).setTitle("Last cast")
                                .setMessage(if (l == null) "Nothing sent yet." else "${l.type}${if (l.live) " (live)" else ""}\n\n${l.url}\n\n--- phone relay ---\n${c.relayLog()}")
                                .setPositiveButton("Copy") { _, _ -> (getSystemService(CLIPBOARD_SERVICE) as android.content.ClipboardManager).setPrimaryClip(android.content.ClipData.newPlainText("cast", l?.url ?: "")) }
                                .setNegativeButton("Close", null).show()
                        }
                    }
                }.show()
        } else cast()
    }

    // ---- fullscreen video ----
    private var customView: View? = null
    private var fsCastBtn: View? = null
    private var fsWake: (() -> Unit)? = null   // shows the fullscreen cast button again for a moment
    private var customCallback: WebChromeClient.CustomViewCallback? = null

    private fun exitFullScreen() {
        val v = customView ?: return
        customView = null
        (window.decorView as FrameLayout).removeView(v)
        fsCastBtn?.let { (window.decorView as FrameLayout).removeView(it) }; fsCastBtn = null; fsWake = null
        customCallback?.onCustomViewHidden(); customCallback = null
        androidx.core.view.WindowInsetsControllerCompat(window, window.decorView).show(androidx.core.view.WindowInsetsCompat.Type.systemBars())
    }

    private fun setBars(show: Boolean) {
        if (show != barsHidden) return
        barsHidden = !show; scrollAcc = 0; barsToggledAt = android.os.SystemClock.uptimeMillis()
        val content = findViewById<android.view.ViewGroup>(R.id.content)
        android.transition.TransitionManager.beginDelayedTransition(content, android.transition.ChangeBounds().setDuration(160))
        val v = if (show) View.VISIBLE else View.GONE
        findViewById<View>(R.id.topBar).visibility = v
        findViewById<View>(R.id.bottomBar).visibility = v
    }

    /** The reload button turns into a stop button (a cross) while a page is loading. */
    private fun syncReloadIcon() {
        val res = if (progress.visibility == View.VISIBLE) R.drawable.ic_close else R.drawable.ic_reload
        btnReload.setImageResource(res)
        findViewById<android.widget.ImageView?>(R.id.btnReloadBar)?.setImageResource(res)
    }

    // ---- the "scroll to top" button: the phone's version of clicking the active tab on the desktop ----
    private var topAcc = 0
    private val topTimeout = Runnable { hideToTop() }

    /** Shows the button when the reader scrolls back up from more than two screens down; scrolling on, or a short wait, hides it. */
    private fun updateToTop(y: Int, dy: Int) {
        if (!prefs.scrollTopButton || y < 2 * container.height) { hideToTop(); return }
        if ((dy > 0) != (topAcc > 0)) topAcc = 0
        topAcc += dy
        if (topAcc > dp(16)) hideToTop()
        else if (topAcc < -dp(48)) {
            if (toTop.visibility != View.VISIBLE) {
                toTop.alpha = 0f; toTop.visibility = View.VISIBLE
                toTop.animate().alpha(1f).setDuration(120).start()
            }
            ui.removeCallbacks(topTimeout); ui.postDelayed(topTimeout, 2500)
        }
    }

    private fun hideToTop() {
        topAcc = 0
        ui.removeCallbacks(topTimeout)
        toTop.animate().cancel()
        toTop.visibility = View.GONE
    }

    private fun scrollToTop() {
        hideToTop()
        val t = cur() ?: return
        if (t.home) return
        t.restoreY = -1   // a page still being put back at its old spot must not jump down again
        t.web.evaluateJavascript("window.scrollTo({top:0,behavior:'smooth'})", null)
    }

    private fun onPageScroll(y: Int, oldY: Int) {
        updateToTop(y, y - oldY)
        if (!prefs.hideBarsOnScroll) { setBars(true); return }
        if (android.os.SystemClock.uptimeMillis() - barsToggledAt < 600) return   // ignore the page resizing as the bars move
        if (y <= dp(8)) { setBars(true); return }
        val dy = y - oldY
        val now = android.os.SystemClock.uptimeMillis()
        val dt = (now - lastScrollAt).coerceAtLeast(1L); lastScrollAt = now
        val speed = Math.abs(dy) * 1000f / dt / resources.displayMetrics.density   // dp per second
        if (dy > 0) {
            if (scrollAcc < 0) scrollAcc = 0
            // only a fast scroll hides the bars: slow reading leaves them where they are
            if (speed > 1100f) { scrollAcc += dy; if (scrollAcc > dp(70)) setBars(false) } else scrollAcc = 0
        } else if (dy < 0) {
            if (scrollAcc > 0) scrollAcc = 0
            scrollAcc += dy
            if (scrollAcc < -dp(48)) setBars(true)
        }
    }

    override fun onConfigurationChanged(newConfig: android.content.res.Configuration) {
        super.onConfigurationChanged(newConfig)
        if (::startPage.isInitialized) startPage.refresh()
    }

    private fun newTab(url: String?, priv: Boolean = false, behind: Boolean = false, from: Tab? = null): Tab {
        val w = object : WebView(this) {
            // adds "Web search" to the text-selection toolbar (Copy, Select all, Share ...)
            override fun startActionMode(cb: android.view.ActionMode.Callback?, type: Int): android.view.ActionMode? =
                super.startActionMode(if (cb == null) null else searchActionCallback(this, cb), type)
        }
        w.setOnScrollChangeListener { v, _, y, _, oy ->
            tabs.firstOrNull { it.web === v }?.let { t ->
                // remember the position of the page being read; a jump to the top from far down is the page resetting itself, not the reader
                if (t.url.isNotEmpty() && !(y == 0 && oy > 300)) t.scrolls[t.url.substringBefore('#')] = y
            }
            if (tabs.getOrNull(current)?.web === v) onPageScroll(y, oy)
        }
        var isolated = false
        if (priv) {
            // a separate cookie jar and storage for private tabs, where this device's WebView supports it
            try {
                if (WebViewFeature.isFeatureSupported(WebViewFeature.MULTI_PROFILE)) {
                    WebViewCompat.setProfile(w, PRIVATE_PROFILE); isolated = true
                }
            } catch (_: Throwable) { isolated = false }
        }
        val s = w.settings
        if (priv) { s.cacheMode = android.webkit.WebSettings.LOAD_NO_CACHE; s.setGeolocationEnabled(false) }
        s.javaScriptEnabled = true
        s.domStorageEnabled = true
        s.setSupportMultipleWindows(true)
        s.javaScriptCanOpenWindowsAutomatically = true   // popups are filtered in onCreateWindow: a tap, or a script a moment after one (payment pages open theirs after a network call)
        s.builtInZoomControls = true
        s.displayZoomControls = false
        s.textZoom = prefs.textZoom
        if (!priv) CookieManager.getInstance().setAcceptThirdPartyCookies(w, true)
        else if (isolated) try { ProfileStore.getInstance().getProfile(PRIVATE_PROFILE)?.cookieManager?.setAcceptThirdPartyCookies(w, true) } catch (_: Throwable) { }
        tabs.forEach { it.external = false }
        val tab = Tab(w)
        tab.opener = from
        tab.priv = priv; tab.isolated = isolated
        tab.desktop = prefs.desktopSite
        applyUa(tab)
        applyAutofillPolicy(w)

        w.webViewClient = object : WebViewClient() {
            override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
                val u = request.url
                val scheme = u.scheme ?: return false
                if (scheme == "http" || scheme == "https") {
                    // a Play Store page opens in the Play Store app, like other browsers do
                    if (request.isForMainFrame && request.hasGesture() && u.host == "play.google.com" && (u.path ?: "").startsWith("/store/apps/details")) {
                        val id = u.getQueryParameter("id")
                        if (!id.isNullOrEmpty()) {
                            try { startActivity(Intent(Intent.ACTION_VIEW, Uri.parse("market://details?id=" + Uri.encode(id))).setPackage("com.android.vending")); return true } catch (_: Exception) { }
                        }
                    }
                    // a tapped link to another site whose app is installed (YouTube, Reddit, GitHub…) opens in that app.
                    // Only a real tap on the page itself, never a redirect or script, so sites that push their app cannot loop (see openInApp).
                    if (prefs.openInApps && !tab.priv && request.isForMainFrame && request.hasGesture() && !request.isRedirect &&
                        AdBlock.siteOf(u.host ?: "") != AdBlock.siteOf(Thumbs.hostOf(tab.url)) &&
                        System.currentTimeMillis() - tab.lastAppLaunch > 3000 && openWebLinkInApp(u)) {
                        tab.lastAppLaunch = System.currentTimeMillis()
                        return true
                    }
                    return false
                }
                if (scheme == "intent") {   // intent:// links (Play Store, apps): open the app, else the page's own fallback address
                    val i = try { Intent.parseUri(u.toString(), Intent.URI_INTENT_SCHEME) } catch (_: Exception) { return true }
                    i.addCategory(Intent.CATEGORY_BROWSABLE); i.component = null; i.selector = null
                    return openInApp(view, tab, request, i, i.getStringExtra("browser_fallback_url"))
                }
                return openInApp(view, tab, request, Intent(Intent.ACTION_VIEW, u).addCategory(Intent.CATEGORY_BROWSABLE), null)
            }

            override fun shouldInterceptRequest(view: WebView, request: WebResourceRequest): WebResourceResponse? {
                request.url.toString().let { u ->
                    if (Caster.looksLikeMedia(u)) {
                        val cu = Caster.clean(u)
                        tab.lastMedia = cu
                        if (cu.substringBefore('?').endsWith(".m3u8", true) && !cu.contains("chunklist", true)) tab.lastMaster = cu
                    }
                }
                if (request.isForMainFrame) { tab.netHost = (request.url.host ?: "").removePrefix("www.").lowercase(); return null }
                val pageHost = tab.netHost.ifEmpty { Thumbs.hostOf(tab.url) }
                if (prefs.blockTrackers && !prefs.blockerOff(pageHost) &&
                    AdBlock.shouldBlock(request.url.toString(), pageHost, requestType(request))) {
                    tab.blocked.add(request.url.host + request.url.path.orEmpty().take(60)); while (tab.blocked.size > 60) tab.blocked.pollFirst()
                    return WebResourceResponse("text/plain", "utf-8", ByteArrayInputStream(ByteArray(0)))
                }
                return null
            }

            override fun onPageStarted(view: WebView, url: String, favicon: Bitmap?) {
                loginPopup?.dismiss()
                if (tab.cardAt > 0) offerSaveCard(tab)   // the page was left without a tap we recognised as Pay
                if (tab === cur()) clearStuckPull()
                tab.blocked.clear(); tab.hiddenCss = ""
                tab.readable = false; tab.readerOn = false; if (tab === cur()) updateReaderBtn()
                if (tabs.getOrNull(current)?.web === view) setBars(true)
                if (url.startsWith("about:")) return
                // a site you set to desktop or mobile keeps that choice; others follow the default
                val wantDesktop = when (prefs.siteMode(Thumbs.hostOf(url))) { "d" -> true; "m" -> false; else -> prefs.desktopSite }
                if (wantDesktop != tab.desktop && (url.startsWith("http://") || url.startsWith("https://"))) {
                    tab.desktop = wantDesktop; applyUa(tab); ui.post { tab.web.reload() }
                }
                val typing = urlBar.hasFocus() && urlBar.text.toString() != tab.url   // a page that starts now must not wipe what you are typing
                tab.url = url; tab.netHost = Thumbs.hostOf(url); tab.home = false; tab.returnUrl = ""; tab.icon = favicon ?: tab.icon
                if (tab === cur()) { if (!typing) urlBar.setText(url); progress.visibility = View.VISIBLE; syncReloadIcon(); pillFill.setColor(tc(R.attr.mbAccent)); pillFill.set(5); updateChrome() }
            }

            // redirects and in-page (single page app) navigation never reach onPageFinished: keep the address in step
            override fun doUpdateVisitedHistory(view: WebView, url: String, isReload: Boolean) {
                if (url.startsWith("about:") || tab.home) return
                tab.url = url
                restoreScroll(tab, url)
                if (tab === cur() && !urlBar.hasFocus()) { urlBar.setText(url); updateChrome() }
            }

            override fun onPageCommitVisible(view: WebView, url: String) {
                restoreScroll(tab, url)
                if (prefs.blockTrackers && !url.startsWith("about:")) view.evaluateJavascript(HIDE_JS, null)
            }

            override fun onPageFinished(view: WebView, url: String) {
                if (url.startsWith("about:")) return
                restoreScroll(tab, url)
                if (tab.fresh) { tab.fresh = false; view.clearHistory() }
                view.evaluateJavascript(DRAG_GUARD_JS, null)
                detectReadable(tab)
                view.evaluateJavascript(CARD_JS, null)            // already there when the WebView can run scripts at document start
                view.evaluateJavascript(LOGIN_CAPTURE_JS, null)   // also in private tabs: filling works there, saving does not (see offerSaveLogin)
                if (prefs.blockTrackers) view.evaluateJavascript(HIDE_JS, null)
                if (prefs.hideCookies && cookieJs.isNotEmpty() && url.startsWith("http")) view.evaluateJavascript(cookieJs, null)
                if (prefs.beta && caster?.available != false) view.evaluateJavascript(CAST_JS, null)
                tab.url = url
                tab.title = view.title ?: ""
                if (!tab.priv) Store.addVisit(url, tab.title)
                if (tab === cur()) { progress.visibility = View.INVISIBLE; syncReloadIcon(); pillFill.set(100); swipe.isRefreshing = false; updateChrome() }
                ui.postDelayed({ afterLoad(tab, url) }, 1500)
            }
        }
        w.addJavascriptInterface(object {
            @JavascriptInterface fun blockRefresh(b: Boolean) { refreshBlocked = b }
            @JavascriptInterface fun defuse(host: String): String = org.json.JSONArray(AdBlock.scriptDefuse(host)).toString()
            @JavascriptInterface fun cast() { runOnUiThread { castAction(tab) } }
            @JavascriptInterface fun loginFocus(url: String, x: Float, top: Float, bottom: Float, w: Float) { runOnUiThread { showLoginPopup(tab, url, x.toInt(), top.toInt(), bottom.toInt(), w.toInt()) } }
            @JavascriptInterface fun loginBlur() { runOnUiThread { if (cardPopupId.isEmpty()) loginPopup?.dismiss() } }
            @JavascriptInterface fun loginForm(url: String) { runOnUiThread { onLoginForm(tab, url) } }
            @JavascriptInterface fun loginSubmitted(url: String, user: String, pass: String) { runOnUiThread { offerSaveLogin(tab, url, user, pass) } }
            @JavascriptInterface fun cardField(kind: String, value: String) { runOnUiThread { onCardField(tab, kind, value.take(100)) } }
            @JavascriptInterface fun cardSubmit() { runOnUiThread { offerSaveCard(tab) } }
            @JavascriptInterface fun cosmetic(host: String, ids: String, classes: String, first: Int): String {
                if (!prefs.blockTrackers || prefs.blockerOff(host)) return ""   // the per-site switch turns off page-element hiding too
                return try {
                    fun list(j: String): List<String> { val a = org.json.JSONArray(j); return (0 until a.length()).map { a.getString(it) } }
                    AdBlock.cosmeticCss(host, list(ids), list(classes), first == 1).also { if (it.isNotEmpty()) tab.hiddenCss = (tab.hiddenCss + "\n" + it).takeLast(4000) }
                } catch (_: Exception) { "" }
            }
        }, "mbNative")
        if (WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER)) {
            try {
                WebViewCompat.addWebMessageListener(w, "mbCard", setOf("*")) { _, msg, origin, main, proxy ->
                    try { onCardMessage(tab, org.json.JSONObject(msg.data ?: ""), origin.toString(), main, proxy) } catch (_: Exception) { }
                }
            } catch (_: Exception) { }
        }
        if (WebViewFeature.isFeatureSupported(WebViewFeature.DOCUMENT_START_SCRIPT)) {
            try { androidx.webkit.WebViewCompat.addDocumentStartJavaScript(w, DEFUSE_JS, setOf("*")) } catch (_: Exception) { }
            try { androidx.webkit.WebViewCompat.addDocumentStartJavaScript(w, CARD_JS, setOf("*")) } catch (_: Exception) { }   // "*" = in payment iframes too
        }
        w.setOnTouchListener { _, ev -> if (ev.actionMasked == MotionEvent.ACTION_DOWN) { lastTouchAt = System.currentTimeMillis(); lastTouchX = ev.x.toInt(); lastTouchY = ev.y.toInt(); tab.restoreY = -1; refreshBlocked = false; refreshOutside = when (prefs.pullArea) { "top" -> ev.y > w.height / 3f; "bottom" -> ev.y < w.height * 2f / 3f; else -> false }; if (swipe.isRefreshing && w.progress >= 100) swipe.isRefreshing = false }; false }
        w.webChromeClient = object : WebChromeClient() {
            // window.open from a tap (Google / PayPal sign-in popups): a real tab that keeps its opener, so the page can hear back from it
            override fun onCreateWindow(view: WebView, isDialog: Boolean, isUserGesture: Boolean, resultMsg: android.os.Message): Boolean {
                if (!isUserGesture && !isDialog && System.currentTimeMillis() - lastTouchAt > 8000) return false
                // a plain link that opens in a new window needs no opener: open its address in a new tab (same private/normal kind)
                val hit = view.hitTestResult
                val link = hit.extra
                if ((hit.type == WebView.HitTestResult.SRC_ANCHOR_TYPE || hit.type == WebView.HitTestResult.SRC_IMAGE_ANCHOR_TYPE) && link != null && link.startsWith("http")) {
                    newTab(link, tab.priv, from = tab)
                    return false
                }
                // a script popup (Google / PayPal sign-in): a real tab that keeps its opener, so the page can hear back from it
                val t = newTab(null, tab.priv, from = tab)
                t.home = false
                (resultMsg.obj as? WebView.WebViewTransport)?.webView = t.web
                resultMsg.sendToTarget()
                render()
                return true
            }
            override fun onCloseWindow(window: WebView) {
                val i = tabs.indexOfFirst { it.web === window }
                if (i >= 0) closeTab(i)
            }
            // the fullscreen button of a video player (YouTube and others)
            override fun onShowCustomView(view: View, callback: CustomViewCallback) {
                if (customView != null) { callback.onCustomViewHidden(); return }
                customView = view; customCallback = callback
                (window.decorView as FrameLayout).addView(view, FrameLayout.LayoutParams(-1, -1))
                view.setBackgroundColor(android.graphics.Color.BLACK)
                if (prefs.beta && caster?.available != false) {
                    val d = resources.displayMetrics.density
                    val b = android.widget.ImageButton(this@MainActivity).apply {
                        setImageResource(R.drawable.ic_cast)
                        background = android.graphics.drawable.GradientDrawable().apply { shape = android.graphics.drawable.GradientDrawable.OVAL; setColor(0x99000000.toInt()) }
                        setPadding((10 * d).toInt(), (10 * d).toInt(), (10 * d).toInt(), (10 * d).toInt())
                        contentDescription = "Cast"
                        setOnClickListener { cur()?.let { castAction(it) } }
                    }
                    (window.decorView as FrameLayout).addView(b, FrameLayout.LayoutParams((44 * d).toInt(), (44 * d).toInt(), android.view.Gravity.TOP or android.view.Gravity.END).apply { topMargin = (16 * d).toInt(); marginEnd = (16 * d).toInt() })
                    fsCastBtn = b
                    val hide = Runnable { fsCastBtn?.animate()?.alpha(0f)?.setDuration(250)?.withEndAction { fsCastBtn?.visibility = View.GONE }?.start() }
                    fun wake() { b.animate().cancel(); b.visibility = View.VISIBLE; b.alpha = 1f; b.removeCallbacks(hide); b.postDelayed(hide, 3000) }
                    fsWake = { wake() }
                    wake()
                }
                androidx.core.view.WindowInsetsControllerCompat(window, window.decorView).let {
                    it.systemBarsBehavior = androidx.core.view.WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
                    it.hide(androidx.core.view.WindowInsetsCompat.Type.systemBars())
                }
            }
            override fun onHideCustomView() { exitFullScreen() }
            override fun onShowFileChooser(view: WebView, cb: android.webkit.ValueCallback<Array<android.net.Uri>>, params: FileChooserParams): Boolean = showFileChooser(cb, params)
            override fun onProgressChanged(view: WebView, newProgress: Int) {
                if (tab === cur()) {
                    progress.progress = newProgress; pillFill.set(newProgress)
                    if (newProgress >= 100) swipe.isRefreshing = false
                }
            }
            override fun onReceivedTitle(view: WebView, title: String?) { tab.title = title ?: "" }
            override fun onReceivedTouchIconUrl(view: WebView, url: String, precomposed: Boolean) {
                if (!tab.priv) DialIcons.fromTouchIcon(applicationContext, Thumbs.hostOf(tab.url), url)
            }
            override fun onReceivedIcon(view: WebView, icon: Bitmap?) {
                if (icon == null) return
                tab.icon = icon
                if (!tab.priv) { Thumbs.saveIcon(applicationContext, Thumbs.hostOf(tab.url), icon); DialIcons.fromBrowser(applicationContext, Thumbs.hostOf(tab.url), icon) }
                if (tab === cur()) updateChrome()
            }
        }
        w.setDownloadListener { dl, ua, cd, mime, _ ->
            try {
                val req = DownloadManager.Request(Uri.parse(dl))
                req.setMimeType(mime)
                req.addRequestHeader("User-Agent", ua)
                CookieManager.getInstance().getCookie(dl)?.let { req.addRequestHeader("Cookie", it) }
                // the page the download came from: sites such as APKMirror (behind Cloudflare) refuse a download link without it,
                // and the system downloader then sits at "waiting to retry" forever
                tab.url.takeIf { it.startsWith("http") && it != dl }?.let { req.addRequestHeader("Referer", it) }
                req.addRequestHeader("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8")
                req.addRequestHeader("Accept-Language", java.util.Locale.getDefault().toLanguageTag() + ",en;q=0.8")
                req.setNotificationVisibility(DownloadManager.Request.VISIBILITY_VISIBLE_NOTIFY_COMPLETED)
                req.setDestinationInExternalPublicDir(Environment.DIRECTORY_DOWNLOADS, URLUtil.guessFileName(dl, cd, mime))
                val id = (getSystemService(DOWNLOAD_SERVICE) as DownloadManager).enqueue(req)
                Downloads.add(this, id)
                // a tab that only existed to start the download would be left blank: close it and show the downloads
                val stub = !tab.home && !w.canGoBack() && (tab.url.isEmpty() || tab.url == dl || tab.url == "about:blank")
                if (stub) {
                    ui.post {
                        val i = tabs.indexOf(tab)
                        if (i >= 0) { if (tabs.size > 1) { if (!closeToOpener(tab)) closeTab(i) } else { leaveToHome(tab); render() } }
                        startActivity(Intent(this, ItemsActivity::class.java).putExtra("mode", "downloads"))
                    }
                } else Toast.makeText(this, "Downloading… see the Downloads button", Toast.LENGTH_SHORT).show()
            } catch (e: Exception) {
                Toast.makeText(this, "Download failed: ${e.message}", Toast.LENGTH_LONG).show()
            }
        }
        // touch and hold a link or picture on a page: open it elsewhere, copy it, share it
        w.setOnLongClickListener { v ->
            val wv = v as WebView
            val r = wv.hitTestResult
            val t = r.type
            val isLink = t == WebView.HitTestResult.SRC_ANCHOR_TYPE || t == WebView.HitTestResult.SRC_IMAGE_ANCHOR_TYPE
            val isImg = t == WebView.HitTestResult.IMAGE_TYPE || t == WebView.HitTestResult.SRC_IMAGE_ANCHOR_TYPE
            if (!isLink && !isImg) return@setOnLongClickListener false
            val extra = r.extra
            val hnd = android.os.Handler(android.os.Looper.getMainLooper()) { m ->
                val d = m.data
                var link = d.getString("url")
                if (link.isNullOrEmpty() && t == WebView.HitTestResult.SRC_ANCHOR_TYPE) link = extra
                var img = d.getString("src")
                if (img.isNullOrEmpty() && t == WebView.HitTestResult.IMAGE_TYPE) img = extra
                linkMenu(tab, if (isLink) link else null, d.getString("title"), if (isImg) img else null)
                true
            }
            wv.requestFocusNodeHref(hnd.obtainMessage())
            true
        }
        tabs.add(tab)
        if (behind && url != null) {
            // opened behind the current tab: the page you are reading stays on screen
            val u = toUrl(url)
            tab.home = false; tab.url = u
            if (prefs.lazyTabs) tab.pending = u else tab.web.loadUrl(u)
            render()
            return tab
        }
        switchTo(tabs.size - 1)
        if (url != null) navigate(url)
        return tab
    }

    /** Runs a moment after a page loads: keeps a tab preview and refreshes the speed dial thumbnail for known sites. */
    private fun afterLoad(tab: Tab, url: String, tries: Int = 0) {
        if (tab !== cur() || tab.home || tab.url != url || switcher.visibility == View.VISIBLE) return
        // not while a finger is on the page: the software paint would make the scroll stutter
        if (System.currentTimeMillis() - lastTouchAt < 800 && tries < 3) { ui.postDelayed({ afterLoad(tab, url, tries + 1) }, 1000); return }
        val shot = capture(tab, 360) ?: return
        tab.thumb = shot
        if (tab.priv) return
        val host = Thumbs.hostOf(url)
        val root = Uri.parse(url).path.let { it.isNullOrEmpty() || it == "/" }
        val age = Thumbs.ageMs(this, host)
        if (!(root || age == Long.MAX_VALUE) || age <= 6 * 3600_000L) return
        val known = host in Settings.dialHosts() || Store.bookmarkList().any { Thumbs.hostOf(it.url) == host }
        if (known) {
            Thumbs.saveThumb(this, host, shot)
        }
    }

    /** Keeps a preview for a speed dial site while its page is still on screen (so quick visits are not missed). */
    private fun saveThumbIfWanted(t: Tab) {
        val host = Thumbs.hostOf(t.url)
        if (host.isEmpty() || t.web.progress < 100 || Thumbs.thumb(this, host) != null) return
        if (host !in Settings.dialHosts()) return
        capture(t, 360)?.let { Thumbs.saveThumb(this, host, it) }
    }

    // ---- pictures for speed dials that have none yet: load them one by one in a hidden page view ----
    private val thumbTried = HashSet<String>()
    private var thumbBusy = false

    private fun fetchMissingThumbs() {
        if (thumbBusy || !Settings.thumbnails()) return
        val queue = ArrayDeque(Settings.dialUrls().filter { u ->
            val h = Thumbs.hostOf(u); h.isNotEmpty() && Thumbs.thumb(this, h) == null && thumbTried.add(h)
        }.take(10))
        if (queue.isEmpty()) return
        thumbBusy = true
        val root = findViewById<ViewGroup>(android.R.id.content)
        val w = resources.displayMetrics.widthPixels
        val hv = WebView(this)
        hv.alpha = 0.01f
        hv.settings.javaScriptEnabled = true; hv.settings.domStorageEnabled = true
        hv.settings.userAgentString = hv.settings.userAgentString.replace("; wv", "")
        root.addView(hv, 0, FrameLayout.LayoutParams(w, (w * 0.62f).toInt()))
        lateinit var next: () -> Unit
        var current = ""
        hv.webViewClient = object : WebViewClient() {
            override fun onPageFinished(view: WebView, url: String) {
                if (url.startsWith("about:") || current.isEmpty()) return
                val host = Thumbs.hostOf(current); val at = current
                ui.postDelayed({
                    if (at != current) return@postDelayed
                    try {
                        val full = Bitmap.createBitmap(w, (w * 0.62f).toInt(), Bitmap.Config.ARGB_8888)
                        hv.draw(Canvas(full))
                        Thumbs.saveThumb(this@MainActivity, host, Bitmap.createScaledBitmap(full, 360, (360 * 0.62f).toInt(), true))
                    } catch (_: Throwable) { }
                    next()
                }, 2500)
            }
        }
        next = {
            val u = queue.removeFirstOrNull()
            if (u == null || isFinishing) {
                current = ""; root.removeView(hv); hv.destroy(); thumbBusy = false
                if (cur()?.home == true) startPage.refresh()
            } else {
                current = u; hv.loadUrl(u)
                val started = u
                ui.postDelayed({ if (current == started) next() }, 15000)   // give up on pages that never finish
            }
        }
        next()
    }

    // Drawing a page into a bitmap makes the engine paint it in software on the main thread. The page is drawn straight
    // into the small preview (scaled canvas) instead of a full-screen bitmap that is then shrunk: about a tenth of the pixels.
    private fun capture(tab: Tab, outW: Int): Bitmap? {
        val w = tab.web.width
        val h = tab.web.height
        if (w <= 0 || h <= 0) return null
        val ch = minOf(h, (w * 0.62f).toInt())
        val scale = outW.toFloat() / w
        return try {
            val out = Bitmap.createBitmap(outW, (ch * scale).toInt().coerceAtLeast(1), Bitmap.Config.ARGB_8888)
            val c = Canvas(out)
            c.scale(scale, scale)
            tab.web.draw(c)
            out
        } catch (_: Throwable) { null }
    }

    private fun switchTo(i: Int) {
        closeFind(); setBars(true)
        tabs.forEach { it.external = false }   // only the tab opened from another app returns to that app, and only until you use other tabs
        current = i.coerceIn(0, tabs.size - 1)
        render()
    }

    /** Closes every normal tab (kept in Recently closed) and leaves one new tab; private tabs stay. */
    private fun closeAllTabs() {
        tabs.filter { t -> !t.priv }.forEach { t -> rememberClosed(t) }
        val keepPriv = tabs.filter { t -> t.priv }
        tabs.filter { t -> !t.priv }.forEach { t -> t.web.destroy() }
        tabs.removeAll { t -> !t.priv }
        newTab(null); tabs.removeAll(keepPriv); tabs.addAll(keepPriv)
        switchTo(0)
    }

    private fun closeTab(i: Int) {
        if (tabs.size <= 1 && tabs[0].priv) {
            // closing the only tab, and it is private: swap in a normal tab and discard the private one
            val old = tabs[0]
            val fresh = newTab(null)
            tabs.remove(old); old.web.destroy()
            current = tabs.indexOf(fresh); render(); cleanupPrivate(); return
        }
        if (tabs.size <= 1) {
            val t = tabs[0]
            rememberClosed(t)
            t.home = true; t.url = ""; t.title = ""; t.thumb = null; t.icon = null
            t.web.loadUrl("about:blank"); t.web.clearHistory(); render(); return
        }
        val t = tabs.removeAt(i)
        rememberClosed(t)
        (t.web.parent as? ViewGroup)?.removeView(t.web)
        t.web.destroy()
        switchTo(if (current >= tabs.size) tabs.size - 1 else if (i < current) current - 1 else current)
        if (t.priv) cleanupPrivate()
    }

    /** When the last private tab is gone, throw away the separate private storage. */
    private fun cleanupPrivate() {
        if (tabs.any { it.priv }) return
        try {
            if (WebViewFeature.isFeatureSupported(WebViewFeature.MULTI_PROFILE)) ProfileStore.getInstance().deleteProfile(PRIVATE_PROFILE)
        } catch (_: Throwable) { }
    }

    private val privateInfo: View by lazy {
        TextView(this).also {
            it.gravity = android.view.Gravity.CENTER
            it.setPadding(dp(32), dp(32), dp(32), dp(32))
            it.setTextColor(tc(R.attr.mbText))
            it.textSize = 15f
        }
    }

    private fun render() {
        hideToTop()
        loginPopup?.dismiss()
        swipe.isRefreshing = false
        clearStuckPull()
        // while something is playing, the pages of the other tabs stay attached (hidden) so switching tabs does not stop the video or music
        val playing = (getSystemService(AUDIO_SERVICE) as android.media.AudioManager).isMusicActive
        for (i in container.childCount - 1 downTo 0) {
            val c = container.getChildAt(i)
            if (playing && c is WebView && tabs.any { it.web === c }) c.visibility = View.INVISIBLE else container.removeViewAt(i)
        }
        val t = cur() ?: return
        // hidden tabs are paused (animations, video, timers slow down) so they stop using the CPU in the background;
        // while something is playing nothing is paused, since we can't tell which tab the sound comes from
        for (o in tabs) {
            val hide = o !== t && !playing
            if (hide != o.paused) { o.paused = hide; if (hide) o.web.onPause() else o.web.onResume() }
        }
        if (t.home && t.priv) {
            // a private tab shows the speed dial like any other; a slim note at the bottom says what private means here
            setBars(true)
            (startPage.root.parent as? ViewGroup)?.removeView(startPage.root)
            container.addView(startPage.root, FrameLayout.LayoutParams(-1, -1))
            val note = TextView(this).also {
                it.text = "👻  Private tab · history, thumbnails and syncing are off. Tap for details"
                it.textSize = 12.5f; it.gravity = android.view.Gravity.CENTER
                it.setTextColor(tc(R.attr.mbText)); it.setPadding(dp(14), dp(9), dp(14), dp(9))
                it.setBackgroundColor(tc(R.attr.mbCard))
                it.setOnClickListener { _ ->
                    AlertDialog.Builder(this).setTitle("Private tab")
                        .setMessage("History, thumbnails and tab syncing are off for this tab. " +
                            (if (t.isolated) "Cookies and site data are kept apart from your normal tabs and are deleted when you close your private tabs."
                            else "This phone's browser engine can't keep private cookies separate, so sites you sign in to here share cookies with your normal tabs."))
                        .setPositiveButton("OK", null).show()
                }
            }
            container.addView(note, FrameLayout.LayoutParams(-1, -2, android.view.Gravity.BOTTOM))
            urlBar.setText("")
            progress.visibility = View.INVISIBLE; syncReloadIcon(); pillFill.set(0)
            startPage.refresh()
        } else if (t.home) {
            setBars(true)   // the speed dial has nothing to scroll, so the bars must be showing
            (startPage.root.parent as? ViewGroup)?.removeView(startPage.root)
            container.addView(startPage.root, FrameLayout.LayoutParams(-1, -1))
            urlBar.setText("")
            progress.visibility = View.INVISIBLE; syncReloadIcon(); pillFill.set(0)
            startPage.refresh()
            ui.postDelayed({ if (cur()?.home == true) fetchMissingThumbs() }, 1500)
        } else {
            (t.web.parent as? ViewGroup)?.removeView(t.web)
            t.web.visibility = View.VISIBLE
            container.addView(t.web, FrameLayout.LayoutParams(-1, -1))
            urlBar.setText(t.url)
            t.pending?.let { t.pending = null; t.web.loadUrl(it) }
        }
        updateChrome()
    }

    // ---------- reader view (assets/reader.js, shared with the desktop app) ----------
    private val cookieJs: String by lazy { try { assets.open("cookiehide.js").bufferedReader().use { it.readText() } } catch (_: Exception) { "" } }
    private val readerJs: String by lazy { try { assets.open("reader.js").bufferedReader().use { it.readText() } } catch (_: Exception) { "" } }

    private fun updateReaderBtn() {
        val t = cur()
        val show = t != null && !t.home && (t.readable || t.readerOn) && !urlBar.hasFocus()
        btnReader.visibility = if (show) View.VISIBLE else View.GONE
        btnReader.imageTintList = tcl(if (t?.readerOn == true) R.attr.mbAccent else R.attr.mbMuted)
    }

    private fun detectReadable(tab: Tab) {
        if (readerJs.isEmpty() || tab.readerOn) return
        tab.web.postDelayed({
            if (tabs.none { it === tab } || tab.readerOn) return@postDelayed
            tab.web.evaluateJavascript(readerJs + ";window.__mbReader.check()") { r ->
                val ok = r == "true"
                if (ok != tab.readable) { tab.readable = ok; if (tab === cur()) updateReaderBtn() }
            }
        }, 700)
    }

    private fun toggleReader(tab: Tab) {
        if (readerJs.isEmpty()) return
        hideToTop()
        tab.web.evaluateJavascript(readerJs + ";window.__mbReader.toggle()") { r ->
            when (r?.trim('"')) {
                "on" -> tab.readerOn = true
                "off" -> tab.readerOn = false
                else -> { tab.readerOn = false; Toast.makeText(this, "No article found on this page", Toast.LENGTH_SHORT).show() }
            }
            if (tab === cur()) updateReaderBtn()
        }
    }

    private fun updateChrome() {
        val t = cur()
        tabCount.text = tabs.size.toString()
        updatePrivateNotice()
        val isPriv = t?.priv == true
        findViewById<View>(R.id.addressPill).setBackgroundResource(if (isPriv) R.drawable.bg_pill_private else R.drawable.bg_pill)
        urlBar.hint = if (isPriv) "Private: search or type URL" else "Search or type URL"
        val starred = t != null && !t.home && Store.isBookmarked(t.url)
        updateReaderBtn()
        btnStar.setImageResource(if (starred) R.drawable.ic_star_filled else R.drawable.ic_star)
        btnStar.imageTintList = tcl(if (starred) R.attr.mbAccent else R.attr.mbText)
        if (t == null || t.home) {
            siteIcon.setImageResource(R.drawable.ic_search); siteIcon.imageTintList = tcl(R.attr.mbMuted)
        } else {
            val ic = t.icon ?: Thumbs.icon(this, Thumbs.hostOf(t.url))
            if (ic != null) { siteIcon.setImageBitmap(ic); siteIcon.imageTintList = null }
            else { siteIcon.setImageResource(R.drawable.ic_globe); siteIcon.imageTintList = tcl(R.attr.mbMuted) }
        }
        applyWallpaper()
    }

    // ---------- tab switcher ----------
    private fun showSwitcher() {
        hideToTop()
        cur()?.let { if (!it.home) capture(it, 360)?.let { b -> it.thumb = b } }
        switcherMode = if (cur()?.priv == true) 1 else 0
        switcherQuery = ""
        findViewById<EditText>(R.id.switcherFilter).setText("")
        findViewById<View>(R.id.switcherFilter).visibility = View.GONE
        switcher.visibility = View.VISIBLE
        applyWallpaper()
        refreshSwitcher()
    }

    private fun hideSwitcher() { switcher.visibility = View.GONE; applyWallpaper() }

    // ---- recently closed tabs ----
    private fun rememberClosed(t: Tab) {
        if (t.priv || t.home || t.url.isEmpty()) return
        val old = try { org.json.JSONArray(sessionPrefs().getString("closed", "[]")) } catch (_: Exception) { org.json.JSONArray() }
        val a = org.json.JSONArray()
        a.put(org.json.JSONObject().put("url", t.url).put("title", t.title))
        for (i in 0 until minOf(old.length(), 29)) a.put(old.get(i))
        sessionPrefs().edit().putString("closed", a.toString()).apply()
    }

    private class Entry(val title: String, val sub: String, val url: String, val onOpen: () -> Unit)

    // swipe left/right on the tab switcher to move between Tabs, Private, Other devices and Recently closed
    private val switcherSwipes by lazy {
        android.view.GestureDetector(this, object : android.view.GestureDetector.SimpleOnGestureListener() {
            override fun onFling(a: android.view.MotionEvent?, b: android.view.MotionEvent, vx: Float, vy: Float): Boolean {
                if (a == null) return false
                val dx = b.x - a.x; val dy = b.y - a.y
                if (Math.abs(dx) < dp(70) || Math.abs(dx) < Math.abs(dy) * 1.8f || Math.abs(vx) < 600) return false
                val n = switcherMode + if (dx < 0) 1 else -1
                if (n !in 0..3) return false
                switcherMode = n; refreshSwitcher()
                switcherList.translationX = if (dx < 0) dp(60).toFloat() else -dp(60).toFloat(); switcherList.alpha = 0.3f
                switcherList.animate().translationX(0f).alpha(1f).setDuration(160).start()
                return true
            }
        })
    }

    override fun dispatchTouchEvent(ev: android.view.MotionEvent): Boolean {
        if (::switcher.isInitialized && switcher.visibility == View.VISIBLE) switcherSwipes.onTouchEvent(ev)
        if (ev.actionMasked == MotionEvent.ACTION_DOWN) fsWake?.invoke()
        val r = super.dispatchTouchEvent(ev)
        // a pull that was cut short (page changed, touch taken over) can leave the little refresh circle parked on the page
        if (::swipe.isInitialized && (ev.actionMasked == MotionEvent.ACTION_UP || ev.actionMasked == MotionEvent.ACTION_CANCEL)) {
            swipe.postDelayed({ clearStuckPull() }, 450)
        }
        return r
    }

    /** Removes a pull circle that is showing without a refresh running. Disabling the layout resets its pull state. */
    private fun clearStuckPull() {
        if (!::swipe.isInitialized || swipe.isRefreshing) return
        val on = swipe.isEnabled
        swipe.isEnabled = false
        swipe.isEnabled = on && prefs.pullRefresh
    }

    private fun refreshSwitcher() {
        val modes = listOf(R.id.modeTabs, R.id.modePrivate, R.id.modeSynced, R.id.modeClosed)
        modes.forEachIndexed { i, id ->
            val b = findViewById<View>(id)
            if (i == switcherMode) {
                val g = GradientDrawable(); g.cornerRadius = dp(22).toFloat(); g.setColor(0x33808080); b.background = g
            } else b.background = null
        }
        val empty = findViewById<TextView>(R.id.switcherEmpty)
        val q = switcherQuery
        fun match(vararg x: String) = q.isEmpty() || x.any { it.lowercase().contains(q) }

        if (switcherMode <= 1) {
            val wantPriv = switcherMode == 1
            val shownIdx = tabs.indices.filter { tabs[it].priv == wantPriv && match(tabs[it].title, tabs[it].url) }
            switcherTitle.text = (if (wantPriv) "Private tabs" else "Tabs") + " (${tabs.count { it.priv == wantPriv }})"
            empty.visibility = if (shownIdx.isEmpty()) View.VISIBLE else View.GONE
            empty.text = if (wantPriv) "No private tabs open. Tap + to open one." else "No tabs match."
            switcherList.layoutManager = GridLayoutManager(this, 2)
            switcherList.adapter = object : RecyclerView.Adapter<RecyclerView.ViewHolder>() {
                override fun getItemCount() = shownIdx.size
                override fun onCreateViewHolder(parent: ViewGroup, viewType: Int) =
                    object : RecyclerView.ViewHolder(LayoutInflater.from(this@MainActivity).inflate(R.layout.item_tab, parent, false)) {}
                override fun onBindViewHolder(h: RecyclerView.ViewHolder, pos: Int) {
                    val real = shownIdx[pos]
                    val t = tabs[real]
                    val v = h.itemView
                    val label = if (t.home) (if (t.priv) "New private tab" else "Speed Dial") else t.title.ifBlank { t.url }
                    v.findViewById<TextView>(R.id.title).text = label
                    val thumb = v.findViewById<ImageView>(R.id.thumb)
                    val letter = v.findViewById<TextView>(R.id.letter)
                    val icon = v.findViewById<ImageView>(R.id.icon)
                    val shot = t.thumb
                    if (shot != null && !t.home) {
                        thumb.setImageBitmap(shot); thumb.visibility = View.VISIBLE; letter.visibility = View.GONE
                    } else {
                        thumb.visibility = View.GONE; letter.visibility = View.VISIBLE
                        letter.text = if (t.home) (if (t.priv) "👻" else "⌂") else (label.firstOrNull { it.isLetterOrDigit() }?.uppercaseChar() ?: '•').toString()
                        val g = GradientDrawable()
                        g.cornerRadius = dp(12).toFloat()
                        g.setColor(Color.HSVToColor(floatArrayOf(Math.floorMod(label.hashCode(), 360).toFloat(), 0.4f, 0.45f)))
                        letter.background = g
                    }
                    val ic = t.icon
                    if (ic != null) { icon.setImageBitmap(ic); icon.imageTintList = null }
                    else { icon.setImageResource(R.drawable.ic_globe); icon.imageTintList = tcl(R.attr.mbMuted) }
                    v.setOnClickListener { hideSwitcher(); switchTo(real) }
                    v.setOnLongClickListener {
                        val pm = android.widget.PopupMenu(this@MainActivity, v)
                        if (!t.home && t.url.isNotEmpty()) pm.menu.add(0, 1, 0, "Duplicate tab")
                        pm.menu.add(0, 2, 1, "Close tab")
                        pm.setOnMenuItemClickListener { mi ->
                            when (mi.itemId) {
                                1 -> { val u = t.url; val pv = t.priv; hideSwitcher(); newTab(u, pv) }
                                2 -> { val wasLast = tabs.size <= 1; closeTab(real); if (wasLast) hideSwitcher() else refreshSwitcher() }
                            }
                            true
                        }
                        pm.show(); true
                    }
                    v.findViewById<View>(R.id.close).setOnClickListener {
                        val wasLast = tabs.size <= 1
                        closeTab(real)
                        if (wasLast) hideSwitcher() else refreshSwitcher()
                    }
                }
            }
            return
        }

        val rows = mutableListOf<Entry>()
        if (switcherMode == 2) {
            switcherTitle.text = "Other devices"
            val devices = try { org.json.JSONArray(prefs.otherTabs) } catch (_: Exception) { org.json.JSONArray() }
            for (i in 0 until devices.length()) {
                val d = devices.getJSONObject(i); val name = d.optString("device")
                val ts = d.optJSONArray("tabs") ?: continue
                for (j in 0 until ts.length()) {
                    val t = ts.getJSONObject(j); val u = t.optString("url"); val title = t.optString("title").ifBlank { u }
                    if (match(title, u, name)) rows.add(Entry(title, "$name  ·  $u", u) { hideSwitcher(); newTab(u) })
                }
            }
            empty.text = if (prefs.syncConfigured) "No tabs from other devices yet. They appear after each sync." else "Connect to your server in Settings to see tabs from your other devices."
        } else {
            switcherTitle.text = "Recently closed"
            val a = try { org.json.JSONArray(sessionPrefs().getString("closed", "[]")) } catch (_: Exception) { org.json.JSONArray() }
            for (i in 0 until a.length()) {
                val o = a.getJSONObject(i); val u = o.optString("url"); val title = o.optString("title").ifBlank { u }
                if (match(title, u)) rows.add(Entry(title, u, u) {
                    // reopen it and take it off the list
                    val rest = org.json.JSONArray(); for (k in 0 until a.length()) if (k != i) rest.put(a.get(k))
                    sessionPrefs().edit().putString("closed", rest.toString()).apply()
                    hideSwitcher(); newTab(u)
                })
            }
            empty.text = "Nothing was closed recently."
        }
        empty.visibility = if (rows.isEmpty()) View.VISIBLE else View.GONE
        switcherList.layoutManager = LinearLayoutManager(this)
        switcherList.adapter = object : RecyclerView.Adapter<RecyclerView.ViewHolder>() {
            override fun getItemCount() = rows.size
            override fun onCreateViewHolder(parent: ViewGroup, viewType: Int) =
                object : RecyclerView.ViewHolder(LayoutInflater.from(this@MainActivity).inflate(R.layout.item_row, parent, false)) {}
            override fun onBindViewHolder(h: RecyclerView.ViewHolder, pos: Int) {
                val r = rows[pos]; val v = h.itemView
                v.findViewById<TextView>(R.id.title).text = r.title
                v.findViewById<TextView>(R.id.sub).text = r.sub
                val icon = v.findViewById<ImageView>(R.id.icon)
                val ic = Thumbs.icon(this@MainActivity, Thumbs.hostOf(r.url))
                if (ic != null) { icon.setImageBitmap(ic); icon.imageTintList = null }
                else { icon.setImageResource(R.drawable.ic_globe); icon.imageTintList = tcl(R.attr.mbMuted) }
                v.setOnClickListener { r.onOpen() }
            }
        }
    }

    // ---------- navigation ----------
    private fun searchActionCallback(web: WebView, cb: android.view.ActionMode.Callback) = object : android.view.ActionMode.Callback2() {
        private val SEARCH = 0x5eac
        override fun onCreateActionMode(mode: android.view.ActionMode, menu: android.view.Menu): Boolean {
            val ok = cb.onCreateActionMode(mode, menu)
            if (menu.findItem(SEARCH) == null) menu.add(0, SEARCH, 50, "Web search").setShowAsAction(android.view.MenuItem.SHOW_AS_ACTION_IF_ROOM)
            return ok
        }
        override fun onPrepareActionMode(mode: android.view.ActionMode, menu: android.view.Menu) = cb.onPrepareActionMode(mode, menu)
        override fun onActionItemClicked(mode: android.view.ActionMode, item: android.view.MenuItem): Boolean {
            if (item.itemId != SEARCH) return cb.onActionItemClicked(mode, item)
            web.evaluateJavascript("(function(){return String(window.getSelection())})()") {
                val text = try { org.json.JSONArray("[" + (it ?: "\"\"") + "]").getString(0).trim() } catch (e: Exception) { "" }
                if (text.isNotEmpty()) {
                    val e = engineOverride ?: Settings.defaultEngine()
                    newTab(e.url.replace("%s", java.net.URLEncoder.encode(text.take(300), "UTF-8")), tabs.firstOrNull { t -> t.web === web }?.priv == true)
                }
            }
            mode.finish()
            return true
        }
        override fun onDestroyActionMode(mode: android.view.ActionMode) = cb.onDestroyActionMode(mode)
        override fun onGetContentRect(mode: android.view.ActionMode, view: View, outRect: android.graphics.Rect) {
            if (cb is android.view.ActionMode.Callback2) cb.onGetContentRect(mode, view, outRect) else super.onGetContentRect(mode, view, outRect)
        }
    }

    private fun toUrl(input: String): String {
        val s = input.trim()
        if (s.isEmpty()) return ""
        if (Regex("^[a-zA-Z][a-zA-Z0-9+.-]*://").containsMatchIn(s)) return s
        if (!s.contains(' ') && (s.contains('.') || s.startsWith("localhost"))) {
            // routers and other home devices are normally plain http
            val host = s.substringBefore('/').substringBefore('?').substringBefore('#').substringBefore(':')
            return (if (HomeNet.isHomeHost(host) || host.startsWith("localhost")) "http://" else "https://") + s
        }
        val e = engineOverride ?: Settings.defaultEngine()
        return e.url.replace("%s", java.net.URLEncoder.encode(s, "UTF-8"))
    }

    private fun navigate(input: String) {
        val url = toUrl(input)
        if (url.isEmpty()) return
        cur()?.external = false   // the reader took over this tab: Back is an ordinary Back again
        // typed while the tab switcher is open: leave it and show the page. In Private it is browsed privately,
        // in the other sections normally
        if (switcher.visibility == View.VISIBLE) {
            val wantPriv = switcherMode == 1
            val here = cur()
            hideSwitcher()
            if (here == null || here.priv != wantPriv) {
                newTab(url, wantPriv)
                urlBar.clearFocus()
                (getSystemService(INPUT_METHOD_SERVICE) as InputMethodManager).hideSoftInputFromWindow(urlBar.windowToken, 0)
                return
            }
        }
        val t = cur() ?: return
        if (t.home) t.fresh = true
        t.home = false
        t.url = url
        render()
        t.pending = null
        t.web.loadUrl(url)
        urlBar.clearFocus()
        // the page view is added while the search lists are still on screen; attach it again once the layout has settled
        ui.postDelayed({ if (cur() === t && !t.home && !urlBar.hasFocus()) render() }, 250)
        (getSystemService(INPUT_METHOD_SERVICE) as InputMethodManager).hideSoftInputFromWindow(urlBar.windowToken, 0)
    }

    private fun goHome() {
        val t = cur() ?: return
        hideSwitcher()
        val left = if (!t.home) t.url else ""
        leaveToHome(t)
        t.returnUrl = left
        startPage.resetPath()
        render()
    }

    /** Back to the speed dial: the page view is emptied so the old pages don't show up or stay in its history. */
    private fun leaveToHome(t: Tab) {
        if (!t.priv && !t.home) saveThumbIfWanted(t)
        t.home = true; t.url = ""; t.title = ""; t.pending = null
        t.web.loadUrl("about:blank")
        t.fresh = true
    }

    /** Back from the speed dial after pressing Home: reopen the page that was left. */
    private fun returnFromHome(t: Tab): Boolean {
        val u = t.returnUrl
        if (!t.home || u.isEmpty()) return false
        t.returnUrl = ""
        t.home = false; t.url = u; t.pending = null
        t.web.loadUrl(u)
        render()
        return true
    }

    private fun goBack() {
        val t = cur() ?: return
        if (t.readerOn) { toggleReader(t); return }
        if (t.home) { returnFromHome(t); return }
        if (t.web.canGoBack()) webBack(t) else if (!closeToOpener(t)) { leaveToHome(t); render() }
    }

    /** Goes back one page and puts the page back where it was scrolled to (sites that reload or rebuild the page start at the top). */
    private fun webBack(t: Tab) {
        try {
            val l = t.web.copyBackForwardList()
            val target = l.getItemAtIndex(l.currentIndex - 1)?.url?.substringBefore('#')
            val y = if (target != null) t.scrolls[target] else null
            if (target != null && y != null && y > 0) { t.restoreUrl = target; t.restoreY = y } else t.restoreY = -1
        } catch (_: Exception) { t.restoreY = -1 }
        t.web.goBack()
    }

    /** Scrolls a page back to the remembered spot; content that loads late is retried for a few seconds, and touching the page stops it. */
    private fun restoreScroll(t: Tab, url: String) {
        val y = t.restoreY
        if (y <= 0 || url.substringBefore('#') != t.restoreUrl) return
        for (d in longArrayOf(0, 250, 700, 1400, 2500, 4000)) {
            ui.postDelayed({
                if (t.restoreY == y && t.web.scrollY < y - 40) t.web.scrollTo(0, y)
                if (d == 4000L) t.restoreY = -1
            }, d)
        }
    }

    /** Back in a tab that a link opened, with nothing left to go back to: close it and return to the tab it came from. */
    private fun closeToOpener(t: Tab): Boolean {
        val o = t.opener ?: return false
        val oi = tabs.indexOf(o)
        val ti = tabs.indexOf(t)
        if (oi < 0 || ti < 0 || t.web.canGoBack()) { t.opener = null; return false }
        closeTab(ti)
        val ni = tabs.indexOf(o)
        if (ni >= 0) switchTo(ni)
        return true
    }

    // ---------- bookmarks / menu ----------
    // ---------- add page to… (speed dial, bookmarks, home screen) ----------
    private fun addPageTo() {
        val t = cur() ?: return
        if (t.home || t.url.isEmpty()) return
        val title = t.title.ifBlank { Thumbs.hostOf(t.url) }
        val names = arrayOf("Speed dial", "Bookmarks", "Home screen")
        androidx.appcompat.app.AlertDialog.Builder(this).setTitle("Add page to").setItems(names) { _, w ->
            when (w) {
                0 -> addToDialChoice(t, title)
                1 -> addToBookmarkFolder(t, title)
                else -> addToHomeScreen(t, title)
            }
        }.show()
    }

    /** Saves the page as a bookmark in [folder]. If it is already kept somewhere else, offer to move it or keep it in both places. */
    private fun placePage(t: Tab, title: String, folder: String, label: String) {
        val here = Store.cleanPath(folder)
        val base = t.url.trimEnd('#')
        val same = Store.liveBookmarks().filter { it.url.trimEnd('#') == base }
        fun done(msg: String) {
            tab_thumbFor(t); Toast.makeText(this, msg, Toast.LENGTH_SHORT).show()
            if (cur()?.home == true) startPage.refresh()
        }
        when {
            same.any { Store.cleanPath(it.folder) == here } -> Toast.makeText(this, "Already in $label", Toast.LENGTH_SHORT).show()
            same.isEmpty() -> { Store.upsert(base, title, here); done("Added to $label") }
            else -> {
                val where = Store.cleanPath(same[0].folder).removePrefix(Dials.ROOT + "/").ifEmpty { "your bookmarks" }
                androidx.appcompat.app.AlertDialog.Builder(this).setTitle("Already saved")
                    .setMessage("This page is already in “$where”. Keep it there as well as in $label, or move it?")
                    .setPositiveButton("Keep in both") { _, _ ->
                        // bookmarks are kept by address, so the second copy is the same address ending in an empty #
                        val taken = Store.liveBookmarks().map { it.url }.toSet()
                        var u = base + "#"; while (u in taken) u += "#"
                        Store.upsert(u, title, here); done("Added to $label (also kept in $where)")
                    }
                    .setNeutralButton("Move it") { _, _ -> Store.upsert(same[0].url, title, here); done("Moved to $label") }
                    .setNegativeButton("Cancel", null).show()
            }
        }
    }

    private fun addToDialChoice(t: Tab, title: String) {
        val g = Settings.raw("startPage").optJSONArray("groups")
        val labels = ArrayList<String>()
        if (g != null) for (i in 0 until g.length()) labels.add(g.getJSONObject(i).optString("name").ifBlank { "Speed dial ${i + 1}" })
        if (labels.isEmpty()) { Toast.makeText(this, "No speed dial to add to", Toast.LENGTH_SHORT).show(); return }
        fun add(i: Int) { val path = Dials.pathFor(i) ?: return; placePage(t, title, path, labels[i]) }
        if (labels.size == 1) { add(0); return }
        androidx.appcompat.app.AlertDialog.Builder(this).setTitle("Which speed dial?").setItems(labels.toTypedArray()) { _, w -> add(w) }.show()
    }

    private fun addToBookmarkFolder(t: Tab, title: String) {
        val set = sortedSetOf<String>(String.CASE_INSENSITIVE_ORDER)
        for (b in Store.liveBookmarks()) {
            val f = Store.cleanPath(b.folder)
            if (f == Dials.ROOT || f.startsWith(Dials.ROOT + "/")) continue   // those folders are the speed dials
            var p = f
            while (p.isNotEmpty()) { set.add(p); p = p.substringBeforeLast('/', "") }
        }
        val folders = set.toList()
        val labels = ArrayList<String>(); labels.add("Bookmarks (top level)"); labels.addAll(folders); labels.add("＋ New folder…")
        fun save(folder: String) = placePage(t, title, folder, if (folder.isEmpty()) "bookmarks" else "bookmarks / $folder")
        androidx.appcompat.app.AlertDialog.Builder(this).setTitle("Which folder?").setItems(labels.toTypedArray()) { _, w ->
            when (w) {
                0 -> save("")
                labels.size - 1 -> promptFields(this, "New folder", listOf("Folder name (use / for a sub-folder)"), listOf(""), "Create") { v -> if (v[0].isNotEmpty()) save(v[0]) }
                else -> save(folders[w - 1])
            }
        }.setNegativeButton("Cancel", null).show()
    }

    private fun addToHomeScreen(t: Tab, title: String) {
        if (!androidx.core.content.pm.ShortcutManagerCompat.isRequestPinShortcutSupported(this)) {
            Toast.makeText(this, "Your launcher can't add shortcuts", Toast.LENGTH_LONG).show(); return
        }
        val host = Thumbs.hostOf(t.url)
        val src = Thumbs.icon(this, host) ?: DialIcons.get(this, host)
        val size = dp(96)
        val bmp = Bitmap.createBitmap(size, size, Bitmap.Config.ARGB_8888)
        val c = android.graphics.Canvas(bmp)
        val p = android.graphics.Paint(android.graphics.Paint.ANTI_ALIAS_FLAG)
        p.color = android.graphics.Color.HSVToColor(floatArrayOf(Math.floorMod(host.hashCode(), 360).toFloat(), 0.45f, 0.5f))
        c.drawRoundRect(0f, 0f, size.toFloat(), size.toFloat(), size * 0.22f, size * 0.22f, p)
        if (src != null) {
            val pad = size * 0.18f
            c.drawBitmap(src, null, android.graphics.RectF(pad, pad, size - pad, size - pad), android.graphics.Paint(android.graphics.Paint.FILTER_BITMAP_FLAG))
        } else {
            p.color = android.graphics.Color.WHITE; p.textSize = size * 0.5f; p.textAlign = android.graphics.Paint.Align.CENTER; p.isFakeBoldText = true
            c.drawText((title.firstOrNull { it.isLetterOrDigit() }?.uppercaseChar() ?: '•').toString(), size / 2f, size * 0.66f, p)
        }
        val open = Intent(this, MainActivity::class.java).setAction(Intent.ACTION_VIEW).setData(Uri.parse(t.url)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP)
        val info = androidx.core.content.pm.ShortcutInfoCompat.Builder(this, "page-" + t.url.hashCode())
            .setShortLabel(title.take(24)).setLongLabel(title.take(60))
            .setIcon(androidx.core.graphics.drawable.IconCompat.createWithBitmap(bmp)).setIntent(open).build()
        androidx.core.content.pm.ShortcutManagerCompat.requestPinShortcut(this, info, null)
    }

    private fun toggleBookmark() {
        val t = cur() ?: return
        if (t.home || t.url.isEmpty()) return
        val on = Store.toggleBookmark(t.url, t.title)
        Toast.makeText(this, if (on) "Bookmarked" else "Bookmark removed", Toast.LENGTH_SHORT).show()
        if (on) tab_thumbFor(t)
        updateChrome()
    }

    private fun tab_thumbFor(t: Tab) {
        val b = capture(t, 360) ?: return
        Thumbs.saveThumb(this, Thumbs.hostOf(t.url), b)
    }

    // ---------- find on this page ----------
    private fun openFind() {
        val bar = findViewById<View>(R.id.findBar)
        val input = findViewById<EditText>(R.id.findInput)
        val count = findViewById<TextView>(R.id.findCount)
        bar.visibility = View.VISIBLE
        fun web() = cur()?.takeIf { !it.home }?.web
        fun listen() = web()?.setFindListener { active, total, _ ->
            count.text = if (input.text.isEmpty()) "" else if (total == 0) "0" else "${active + 1}/$total"
        }
        listen()
        input.addTextChangedListener(object : TextWatcher {
            override fun beforeTextChanged(a: CharSequence?, b: Int, c: Int, d: Int) {}
            override fun onTextChanged(a: CharSequence?, b: Int, c: Int, d: Int) {}
            override fun afterTextChanged(e: Editable?) {
                val q = e?.toString() ?: ""
                if (q.isEmpty()) { web()?.clearMatches(); count.text = "" } else web()?.findAllAsync(q)
            }
        })
        input.setOnEditorActionListener { _, _, _ -> web()?.findNext(true); true }
        findViewById<View>(R.id.findNext).setOnClickListener { web()?.findNext(true) }
        findViewById<View>(R.id.findPrev).setOnClickListener { web()?.findNext(false) }
        findViewById<View>(R.id.findClose).setOnClickListener { closeFind() }
        input.requestFocus()
        (getSystemService(INPUT_METHOD_SERVICE) as InputMethodManager).showSoftInput(input, 0)
    }

    private fun closeFind() {
        val bar = findViewById<View>(R.id.findBar)
        if (bar.visibility != View.VISIBLE) return
        cur()?.web?.clearMatches()
        findViewById<EditText>(R.id.findInput).setText("")
        bar.visibility = View.GONE
        (getSystemService(INPUT_METHOD_SERVICE) as InputMethodManager).hideSoftInputFromWindow(bar.windowToken, 0)
    }

    // ---------- links that want another app ----------
    /**
     * Hands a link to another app the way Chrome does, so sites that push their app (UPS, shops, maps) cannot trap the page in a loop:
     * - a web address wrapped as an app link, with no app named, is just loaded here (otherwise Android asks "app or browser?",
     *   and picking this browser loaded the page again, which asked again);
     * - only a tap opens an app; a page script or redirect gets the page's fallback address, or one quiet offer per site in this tab;
     * - a fallback that is the page already showing is ignored, and an app is not opened twice within a few seconds.
     */
    private fun openInApp(view: WebView, tab: Tab, request: WebResourceRequest, i: Intent, fallback: String?): Boolean {
        val data = i.data
        val web = data?.scheme == "http" || data?.scheme == "https"
        if (web && i.`package` == null) {
            if (request.isForMainFrame && data.toString().substringBefore('#') != tab.url.substringBefore('#')) view.loadUrl(data.toString())
            return true
        }
        val here = tab.url.substringBefore('#')
        val fb = fallback?.takeIf { (it.startsWith("https://") || it.startsWith("http://")) && it.substringBefore('#') != here }
        fun launch() {
            try {
                startActivity(i)
                tab.lastAppLaunch = System.currentTimeMillis()
            } catch (_: Exception) {
                if (fb != null) view.loadUrl(fb)
                else if (web && data.toString().substringBefore('#') != here) view.loadUrl(data.toString())
            }
        }
        if (!request.isForMainFrame && !request.hasGesture()) return true   // frames open apps only from a tap (a bank app from a card check); ad frames try without one
        if (request.hasGesture()) {
            if (System.currentTimeMillis() - tab.lastAppLaunch > 3000) launch()
            return true
        }
        if (fb != null) { view.loadUrl(fb); return true }
        val site = Thumbs.hostOf(tab.url)
        if (tab === cur() && tab.appOffers.add(site)) {
            val name = i.`package`?.let { p -> try { packageManager.getApplicationLabel(packageManager.getApplicationInfo(p, 0)).toString() } catch (_: Exception) { null } }
            com.google.android.material.snackbar.Snackbar.make(findViewById(R.id.content), if (name != null) "This page wants to open $name" else "This page wants to open an app", 6000)
                .setAction("Open") { launch() }.show()
        }
        return true
    }

    /** Opens a web address in an installed app that handles it (not a browser). False when no such app is installed. */
    private fun openWebLinkInApp(u: Uri): Boolean {
        val i = Intent(Intent.ACTION_VIEW, u).addCategory(Intent.CATEGORY_BROWSABLE)
        if (Build.VERSION.SDK_INT >= 30) {
            // Android picks the app (or asks which one) and refuses when only browsers would take the address
            return try { startActivity(i.addFlags(Intent.FLAG_ACTIVITY_REQUIRE_NON_BROWSER)); true } catch (_: Exception) { false }
        }
        return try {
            val pm = packageManager
            val browsers = pm.queryIntentActivities(Intent(Intent.ACTION_VIEW, Uri.parse("https://example.invalid/")).addCategory(Intent.CATEGORY_BROWSABLE), 0)
                .map { it.activityInfo.packageName }.toSet()
            val apps = pm.queryIntentActivities(i, 0).map { it.activityInfo.packageName }.distinct()
                .filter { it != packageName && it !in browsers }
            if (apps.isEmpty()) return false
            if (apps.size == 1) i.setPackage(apps[0])
            startActivity(i); true
        } catch (_: Exception) { false }
    }

    // ---------- offer to save a login that was just submitted ----------
    private fun offerSaveLogin(t: Tab, url: String, user: String, pass: String) {
        if (t.priv || pass.isEmpty() || prefs.passwordMode == "system") return
        if (!Vault.exists(this)) {
            com.google.android.material.snackbar.Snackbar.make(findViewById(R.id.content), "Passwords aren't set up on this phone", 8000)
                .setAction("Set up") { startActivity(Intent(this, PasswordsActivity::class.java)) }.show()
            return
        }
        Vault.tryAutoUnlock(this)
        if (!Vault.unlocked()) { unlockDialog { offerSaveLogin(t, url, user, pass) }; return }
        val origin = Vault.originOf(url) ?: return
        val existing = Vault.findByOrigin(origin).find { it.optString("username") == user }
        if (existing != null && existing.optString("password") == pass) return
        AlertDialog.Builder(this)
            .setTitle(if (existing != null) "Update saved password?" else "Save password?")
            .setMessage(Vault.hostOf(origin) + if (user.isNotBlank()) "\n" + user else "")
            .setPositiveButton(if (existing != null) "Update" else "Save") { _, _ ->
                try {
                    Vault.upsert(this, existing?.optString("id"), origin, existing?.optString("name") ?: "", user, pass, existing?.optString("note") ?: "")
                    VaultSync.runAsync(this) { }
                    Toast.makeText(this, "Saved", Toast.LENGTH_SHORT).show()
                } catch (e: Exception) { Toast.makeText(this, e.message ?: "Couldn't save", Toast.LENGTH_SHORT).show() }
            }
            .setNegativeButton("Not now", null).show()
    }

    // ---------- offer to save a payment card that was just used ----------
    private val cardsAsked = HashSet<String>()   // cards already asked about since the app started: a retried payment must not ask again

    private fun onCardField(t: Tab, kind: String, value: String) {
        if (t.priv || prefs.passwordMode == "system") return
        when (kind) {
            "number" -> t.cardNumber = value
            "name" -> t.cardHolder = value
            "month" -> t.cardMonth = Vault.cardMonth(value)
            "year" -> t.cardYear = Vault.cardYear(value)
            "exp" -> { val (m, y) = Vault.cardExpiry(value); t.cardMonth = m; t.cardYear = y }
            else -> return
        }
        t.cardAt = System.currentTimeMillis()
    }

    /** Asks once the number and the expiry date are both known; until then the fields stay collected. */
    private fun offerSaveCard(t: Tab) {
        if (t.cardAt > 0 && System.currentTimeMillis() - t.cardAt > 10 * 60_000L) t.clearCard()   // typed long ago, not this payment
        val number = t.cardNumber; val month = t.cardMonth; val year = t.cardYear; val holder = t.cardHolder
        if (number.isEmpty() || month.isEmpty() || year.isEmpty()) return
        t.clearCard()
        askSaveCard(number, holder, month, year)
    }

    private fun askSaveCard(number: String, holder: String, month: String, year: String) {
        if (isFinishing || isDestroyed || Vault.sha("$number $month $year") in cardsAsked) return
        if (!Vault.exists(this)) {
            com.google.android.material.snackbar.Snackbar.make(findViewById(R.id.content), "Set up passwords to save cards on this phone", 8000)
                .setAction("Set up") { startActivity(Intent(this, PasswordsActivity::class.java)) }.show()
            return
        }
        Vault.tryAutoUnlock(this)
        cardsAsked.add(Vault.sha("$number $month $year"))
        if (!Vault.unlocked()) { unlockDialog { showSaveCard(number, holder, month, year) }; return }
        showSaveCard(number, holder, month, year)
    }

    private fun showSaveCard(number: String, holder: String, month: String, year: String) {
        val existing = Vault.findCard(number)
        if (existing != null && Vault.cardMonth(existing.optString("expMonth")) == month && Vault.cardYear(existing.optString("expYear")) == year) return
        AlertDialog.Builder(this)
            .setTitle(if (existing != null) "Update saved card?" else "Save card?")
            .setMessage("•••• ${number.takeLast(4)}  exp $month/$year" + (if (holder.isNotBlank()) "\n" + holder else "") + "\n\nThe security code is not saved.")
            .setPositiveButton(if (existing != null) "Update" else "Save") { _, _ ->
                try {
                    Vault.saveCard(this, existing?.optString("id"), holder.ifBlank { existing?.optString("holder") ?: "" }, number, month, year, existing?.optString("cvv") ?: "")
                    VaultSync.runAsync(this) { }
                    Toast.makeText(this, "Card saved", Toast.LENGTH_SHORT).show()
                } catch (e: Exception) { Toast.makeText(this, e.message ?: "Couldn't save", Toast.LENGTH_SHORT).show() }
            }
            .setNegativeButton("Not now", null).show()
    }

    // ---------- fill a saved card ----------
    private var lastTouchX = 0
    private var lastTouchY = 0
    private var cardPopupId = ""                       // the frame whose field the list on screen belongs to; empty = a login list
    private var fillCard: org.json.JSONObject? = null  // the card that was picked, for the few seconds in which frames may ask for it
    private var fillOrigin = ""
    private var fillTab: Tab? = null
    private var fillAt = 0L
    private val fillAsked = HashSet<String>()

    /** [origin] comes from the WebView, not from the page, so it can be trusted; everything in [m] is the page's word. */
    private fun onCardMessage(t: Tab, m: org.json.JSONObject, origin: String, main: Boolean, proxy: androidx.webkit.JavaScriptReplyProxy) {
        val id = m.optString("id").take(40)
        if (id.isEmpty()) return
        when (m.optString("t")) {
            "hi" -> {
                if (main) t.cardFrames.clear()   // a new page
                if (t.cardFrames.size >= 60) t.cardFrames.remove(t.cardFrames.keys.first())
                t.cardFrames[id] = CardFrame(origin, proxy)
            }
            "blur" -> if (id == cardPopupId) { loginPopup?.dismiss(); cardPopupId = "" }
            "focus" -> {
                t.cardFrames[id] = CardFrame(origin, proxy)
                val gap = (28 * resources.displayMetrics.density).toInt()
                // a frame does not know where it is on the page, so there the list goes by the tap
                if (main) showCardPopup(t, id, m.optInt("x"), m.optInt("top"), m.optInt("bottom"), m.optInt("w"))
                else showCardPopup(t, id, lastTouchX - gap * 2, lastTouchY - gap, lastTouchY + gap, 0)
            }
            "have" -> {
                val c = fillCard ?: return
                if (t !== fillTab || origin != fillOrigin || System.currentTimeMillis() - fillAt > 3000 || !fillAsked.remove(id)) return
                val a = m.optJSONArray("have") ?: return
                val have = (0 until a.length()).map { a.optString(it) }
                val out = org.json.JSONObject()
                if ("number" in have) out.put("number", c.optString("number").filter(Char::isDigit))
                if ("name" in have) out.put("name", c.optString("holder"))
                if ("month" in have || "exp" in have) out.put("month", Vault.cardMonth(c.optString("expMonth")))
                if ("year" in have || "exp" in have) out.put("year", Vault.cardYear(c.optString("expYear")))
                if ("cvc" in have) out.put("cvc", c.optString("cvv"))
                if (out.length() > 0) proxy.postMessage(org.json.JSONObject().put("fill", out).toString())
            }
        }
    }

    /** The saved cards under a card field. Only on https pages, and nothing at all when no card is saved. */
    private fun showCardPopup(t: Tab, id: String, x: Int, top: Int, bottom: Int, w: Int) {
        val frame = t.cardFrames[id] ?: return
        if (prefs.passwordMode == "system" || t !== cur() || t.home || !frame.origin.startsWith("https://") || !t.url.startsWith("https://") || !Vault.exists(this)) return
        Vault.tryAutoUnlock(this)
        val rows = if (!Vault.unlocked()) listOf(Row("Unlock to fill a card", "Your saved cards", R.drawable.ic_card) { unlockDialog { showCardPopup(t, id, x, top, bottom, w) } })
        else Vault.listCards().map { c ->
            Row("•••• " + c.optString("number").filter(Char::isDigit).takeLast(4),
                listOf(c.optString("holder"), "exp ${c.optString("expMonth")}/${c.optString("expYear")}").filter { it.isNotBlank() }.joinToString("  "), R.drawable.ic_card) { sendCard(t, frame.origin, c) }
        }
        if (rows.isEmpty()) return
        loginPopup?.dismiss()
        showFieldPopup(t, rows, x, top, bottom, w)
        cardPopupId = id
    }

    /** Asks the frames of the site whose field was tapped what they have; each answer gets just those fields (see "have"). */
    private fun sendCard(t: Tab, origin: String, card: org.json.JSONObject) {
        if (t !== cur()) return
        fillCard = card; fillOrigin = origin; fillTab = t; fillAt = System.currentTimeMillis(); fillAsked.clear()
        for ((id, f) in t.cardFrames.toList()) if (f.origin == origin) {
            fillAsked.add(id)
            try { f.proxy.postMessage("{\"ask\":1}") } catch (_: Exception) { }
        }
        ui.postDelayed({ if (System.currentTimeMillis() - fillAt >= 3000) { fillCard = null; fillTab = null; fillAsked.clear() } }, 3100)
    }

    // ---------- unlock prompt when a login page needs the passwords ----------
    private var offeredFor = ""

    /** A login form appeared: unlock the passwords if they are locked, then offer the saved login for this site. */
    private fun onLoginForm(t: Tab, url: String) {
        if (prefs.passwordMode == "system" || !prefs.autoFillLogins || t !== cur() || !Vault.exists(this) || offeredFor == url) return
        offeredFor = url
        Vault.tryAutoUnlock(this)
        if (!Vault.unlocked()) { if (Vault.isDevice(this)) return; unlockDialog { offerFill(t) }; return }
        offerFill(t)
    }

    private fun offerFill(t: Tab) {
        val origin = Vault.originOf(t.url) ?: return
        val found = Vault.findByOrigin(origin)
        if (found.isEmpty() || t !== cur()) return
        if (found.size == 1) injectLogin(t, found[0], quiet = true) else showLoginPopup(t, t.url, 0, 0, 0, 0)
    }

    private var loginPopup: android.widget.PopupWindow? = null

    /** The saved-logins list under a username or password field, like other password managers show. Works in private tabs too. */
    private fun showLoginPopup(t: Tab, url: String, x: Int, top: Int, bottom: Int, w: Int) {
        loginPopup?.dismiss(); cardPopupId = ""
        if (prefs.passwordMode == "system" || t !== cur() || t.home) return   // the Android autofill service handles it
        val origin = Vault.originOf(url)
        val rows = ArrayList<Row>()
        if (!Vault.exists(this)) rows.add(Row("Set up passwords", "Save logins on this phone", R.drawable.ic_key) { startActivity(Intent(this, PasswordsActivity::class.java)) })
        else {
            Vault.tryAutoUnlock(this)
            if (!Vault.unlocked()) rows.add(Row("Unlock passwords", "Fill your saved logins", R.drawable.ic_key) { unlockDialog { showLoginPopup(t, url, x, top, bottom, w) } })
            else {
                if (origin != null) for (e in Vault.findByOrigin(origin))
                    rows.add(Row(Vault.hostOf(origin), e.optString("username").ifBlank { "(no user name)" }, R.drawable.ic_globe) { injectLogin(t, e) })
                rows.add(Row("Go to my vault", "All saved passwords", R.drawable.ic_key) { startActivity(Intent(this, PasswordsActivity::class.java)) })
            }
        }
        showFieldPopup(t, rows, x, top, bottom, w)
    }

    private class Row(val title: String, val sub: String, val icon: Int, val run: () -> Unit)

    /** A list under a field of the page; the position is in the page's own pixels. */
    private fun showFieldPopup(t: Tab, rows: List<Row>, x: Int, top: Int, bottom: Int, w: Int) {
        val d = resources.displayMetrics.density
        fun px(v: Int) = (v * d).toInt()
        val col = LinearLayout(this); col.orientation = LinearLayout.VERTICAL
        val bg = GradientDrawable(); bg.cornerRadius = px(10).toFloat(); bg.setColor(tc(R.attr.mbCard)); bg.setStroke(px(1), tc(R.attr.mbLine))
        col.background = bg; col.elevation = px(8).toFloat()
        lateinit var pop: android.widget.PopupWindow
        for (r in rows) {
            val line = LinearLayout(this); line.orientation = LinearLayout.HORIZONTAL; line.gravity = Gravity.CENTER_VERTICAL
            line.setPadding(px(14), px(10), px(14), px(10))
            val tv = android.util.TypedValue(); theme.resolveAttribute(android.R.attr.selectableItemBackground, tv, true); line.setBackgroundResource(tv.resourceId)
            val ic = ImageView(this); ic.setImageResource(r.icon); ic.imageTintList = android.content.res.ColorStateList.valueOf(tc(R.attr.mbMuted))
            line.addView(ic, LinearLayout.LayoutParams(px(24), px(24)).also { it.marginEnd = px(14) })
            val txt = LinearLayout(this); txt.orientation = LinearLayout.VERTICAL
            val a = TextView(this); a.text = r.title; a.textSize = 16f; a.setTextColor(tc(R.attr.mbText)); a.maxLines = 1; a.ellipsize = android.text.TextUtils.TruncateAt.END
            val b = TextView(this); b.text = r.sub; b.textSize = 14f; b.setTextColor(tc(R.attr.mbMuted)); b.maxLines = 1; b.ellipsize = android.text.TextUtils.TruncateAt.END
            txt.addView(a); txt.addView(b)
            line.addView(txt, LinearLayout.LayoutParams(0, -2, 1f))
            line.setOnClickListener { pop.dismiss(); r.run() }
            col.addView(line, LinearLayout.LayoutParams(-1, -2))
        }
        val screenW = resources.displayMetrics.widthPixels
        val width = minOf(maxOf(w, px(280)), screenW - px(16))
        pop = android.widget.PopupWindow(col, width, ViewGroup.LayoutParams.WRAP_CONTENT, false)   // not focusable: the keyboard and the field keep focus
        pop.isOutsideTouchable = true
        loginPopup = pop
        col.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED))
        val loc = IntArray(2); t.web.getLocationOnScreen(loc)
        val vis = android.graphics.Rect(); window.decorView.getWindowVisibleDisplayFrame(vis)
        var yy = loc[1] + bottom + px(4)
        if (bottom == 0) yy = loc[1] + px(80)
        if (yy + col.measuredHeight > vis.bottom) yy = maxOf(vis.top, loc[1] + top - col.measuredHeight - px(4))   // no room below (keyboard): above the field
        val xx = (loc[0] + x).coerceIn(px(8), maxOf(px(8), screenW - width - px(8)))
        try { pop.showAtLocation(t.web, Gravity.NO_GRAVITY, xx, yy) } catch (_: Exception) { }
    }

    /** Asks for the master password, with the choice of staying unlocked. [then] runs once it is unlocked. */
    private fun unlockDialog(then: () -> Unit) {
        val col = LinearLayout(this); col.orientation = LinearLayout.VERTICAL; col.setPadding((20 * resources.displayMetrics.density).toInt(), (8 * resources.displayMetrics.density).toInt(), (20 * resources.displayMetrics.density).toInt(), 0)
        val pw = EditText(this); pw.hint = "Master password"; pw.setSingleLine()
        pw.inputType = android.text.InputType.TYPE_CLASS_TEXT or android.text.InputType.TYPE_TEXT_VARIATION_PASSWORD
        val keep = android.widget.CheckBox(this); keep.text = "Keep passwords unlocked"; keep.isChecked = prefs.vaultKeep != "app"
        col.addView(pw); col.addView(keep)
        val dlg = AlertDialog.Builder(this).setTitle("Unlock passwords").setView(col)
            .setPositiveButton("Unlock", null).setNegativeButton("Not now", null).create()
        dlg.setOnShowListener {
            dlg.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener {
                val m = pw.text.toString()
                if (keep.isChecked && prefs.vaultKeep == "app") prefs.vaultKeep = "always" else if (!keep.isChecked) prefs.vaultKeep = "app"
                dlg.getButton(AlertDialog.BUTTON_POSITIVE).isEnabled = false
                Thread {
                    val ok = Vault.unlock(this, m)
                    runOnUiThread {
                        if (ok) { dlg.dismiss(); then() }
                        else { pw.error = "Wrong password"; dlg.getButton(AlertDialog.BUTTON_POSITIVE).isEnabled = true }
                    }
                }.start()
            }
        }
        dlg.show()
    }

    // ---------- fill a saved login into the page ----------
    private fun fillLogin() {
        val t = cur()
        if (t == null || t.home) { Toast.makeText(this, "Open a login page first", Toast.LENGTH_SHORT).show(); return }
        Vault.tryAutoUnlock(this)
        if (!Vault.exists(this)) { Toast.makeText(this, "Set up passwords first (Settings > Personal data)", Toast.LENGTH_LONG).show(); return }
        if (!Vault.unlocked()) { unlockDialog { fillLogin() }; return }
        val origin = Vault.originOf(t.url) ?: return
        val found = Vault.findByOrigin(origin)
        when {
            found.isEmpty() -> Toast.makeText(this, "No saved login for ${Vault.hostOf(origin)}", Toast.LENGTH_LONG).show()
            found.size == 1 -> injectLogin(t, found[0])
            else -> AlertDialog.Builder(this).setTitle("Choose a login")
                .setItems(found.map { it.optString("username").ifBlank { "(no user name)" } }.toTypedArray()) { _, i -> injectLogin(t, found[i]) }.show()
        }
    }

    private fun injectLogin(t: Tab, e: org.json.JSONObject, quiet: Boolean = false) {
        val u = org.json.JSONObject.quote(e.optString("username")); val p = org.json.JSONObject.quote(e.optString("password"))
        val js = """(function(u,p){
            function set(el,v){var d=Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value');d.set.call(el,v);
              el.dispatchEvent(new Event('input',{bubbles:true}));el.dispatchEvent(new Event('change',{bubbles:true}));}
            var all=[].slice.call(document.querySelectorAll('input')).filter(function(i){return i.offsetParent!==null||i.type==='password';});
            var pw=all.filter(function(i){return i.type==='password';})[0];
            var user=null;
            if(pw){for(var k=all.indexOf(pw)-1;k>=0;k--){var ty=(all[k].type||'text').toLowerCase();if(['text','email','tel'].indexOf(ty)>-1){user=all[k];break;}}}
            else{user=all.filter(function(i){return ['text','email','tel'].indexOf((i.type||'text').toLowerCase())>-1;})[0];}
            if(user&&u)set(user,u); if(pw)set(pw,p);
            return pw?'ok':(user?'user':'none');})($u,$p);"""
        t.web.evaluateJavascript(js) { r ->
            if (!quiet || !r.contains("none")) Toast.makeText(this, if (r.contains("none")) "No login fields found on this page" else "Filled saved login", Toast.LENGTH_SHORT).show()
        }
    }

    private var lastSelection = ""

    // ---------- edge to edge, wallpaper and the bottom bar ----------
    private var onWallpaper = false
    private var barSignature = ""

    private fun setupEdgeToEdge() {
        androidx.core.view.WindowCompat.setDecorFitsSystemWindows(window, false)
        window.statusBarColor = android.graphics.Color.TRANSPARENT
        window.navigationBarColor = android.graphics.Color.TRANSPARENT
        if (android.os.Build.VERSION.SDK_INT >= 29) window.isNavigationBarContrastEnforced = false
        val content = findViewById<View>(R.id.content)
        androidx.core.view.ViewCompat.setOnApplyWindowInsetsListener(findViewById(R.id.rootFrame)) { _, ins ->
            val bars = ins.getInsets(androidx.core.view.WindowInsetsCompat.Type.systemBars() or androidx.core.view.WindowInsetsCompat.Type.displayCutout())
            val ime = ins.getInsets(androidx.core.view.WindowInsetsCompat.Type.ime())
            content.setPadding(bars.left, bars.top, bars.right, maxOf(bars.bottom, ime.bottom))
            ins
        }
    }

    /** Shows the wallpaper behind the whole screen (status bar to navigation bar) while the speed dial is open. */
    private fun applyWallpaper() {
        val t = cur()
        val wp = if (t?.home == true && !t.priv && switcher.visibility != View.VISIBLE) Wallpapers.drawable(this) else null
        val on = wp != null
        val iv = findViewById<ImageView>(R.id.wallpaper)
        if (on) { if (iv.drawable !== wp) iv.setImageDrawable(wp); iv.visibility = View.VISIBLE } else iv.visibility = View.GONE
        findViewById<View>(R.id.content).setBackgroundColor(if (on) android.graphics.Color.TRANSPARENT else tc(R.attr.mbBg))
        val barBg = if (on) android.graphics.Color.TRANSPARENT else tc(R.attr.mbBar)
        // the top bar and the engine strip share the page's own colour in every theme, so the top looks seamless
        findViewById<View>(R.id.topBar).setBackgroundColor(android.graphics.Color.TRANSPARENT)
        findViewById<View>(R.id.bottomBar).setBackgroundColor(barBg)
        findViewById<View>(R.id.engineStrip).setBackgroundColor(android.graphics.Color.TRANSPARENT)   // the search engine strip: no dark band over the wallpaper
        if (on) {
            val g = android.graphics.drawable.GradientDrawable(); g.cornerRadius = dp(26).toFloat(); g.setColor(android.graphics.Color.argb(0xCC, 0x1C, 0x1A, 0x1A))
            findViewById<View>(R.id.addressPill).background = g
        }
        val fg = if (on) android.graphics.Color.WHITE else tc(R.attr.mbText)
        val hint = if (on) android.graphics.Color.argb(0xB3, 255, 255, 255) else tc(R.attr.mbMuted)
        urlBar.setTextColor(fg); urlBar.setHintTextColor(hint)
        if (on) {
            siteIcon.imageTintList = android.content.res.ColorStateList.valueOf(hint)
            btnReload.imageTintList = android.content.res.ColorStateList.valueOf(fg)
            btnStar.imageTintList = android.content.res.ColorStateList.valueOf(fg)
            findViewById<ImageButton>(R.id.btnMic).imageTintList = android.content.res.ColorStateList.valueOf(fg)
            findViewById<ImageButton>(R.id.btnQr).imageTintList = android.content.res.ColorStateList.valueOf(fg)
        } else {
            btnReload.imageTintList = tcl(R.attr.mbText)
            findViewById<ImageButton>(R.id.btnMic).imageTintList = tcl(R.attr.mbText)
            findViewById<ImageButton>(R.id.btnQr).imageTintList = tcl(R.attr.mbText)
        }
        onWallpaper = on
        startPage.setOnWallpaper(on)
        IconStyle.apply(this, on)
        tintHome()
        val lightBars = !on && androidx.core.graphics.ColorUtils.calculateLuminance(tc(R.attr.mbBg)) > 0.5
        androidx.core.view.WindowCompat.getInsetsController(window, window.decorView).let {
            it.isAppearanceLightStatusBars = lightBars; it.isAppearanceLightNavigationBars = lightBars
        }
    }

    private fun barButton(key: String): View {
        val lp = LinearLayout.LayoutParams(0, -1, 1f)
        if (key == "tabs") {
            val f = FrameLayout(this)
            f.id = R.id.btnTabs; f.tag = key; f.contentDescription = "Tabs"
            val ic = ImageView(this); ic.id = R.id.tabsIcon; ic.layoutParams = FrameLayout.LayoutParams(dp(26), dp(26), android.view.Gravity.CENTER)
            val n = TextView(this); n.id = R.id.tabCount; n.text = tabs.size.toString(); n.textSize = 12f; n.typeface = Typeface.DEFAULT_BOLD
            n.layoutParams = FrameLayout.LayoutParams(-2, -2, android.view.Gravity.CENTER)
            f.addView(ic); f.addView(n)
            tabCount = n
            f.setOnClickListener { if (switcher.visibility == View.VISIBLE) hideSwitcher() else showSwitcher() }
            f.setOnLongClickListener { v ->
                val m = PopupMenu(this, v)
                m.menu.add(0, 1, 0, "New tab"); m.menu.add(0, 2, 1, "New private tab"); m.menu.add(0, 3, 2, "Close this tab")
                m.menu.add(0, 4, 3, "Close all tabs")
                m.setOnMenuItemClickListener {
                    when (it.itemId) {
                        1 -> { hideSwitcher(); newTab(null) }
                        2 -> { hideSwitcher(); newTab(null, true) }
                        3 -> closeTab(current)
                        4 -> { closeAllTabs(); if (switcher.visibility == View.VISIBLE) refreshSwitcher() }
                    }
                    true
                }
                m.show(); true
            }
            f.layoutParams = lp
            return f
        }
        val b = android.widget.ImageButton(this)
        b.tag = key
        b.id = when (key) {
            "downloads" -> R.id.btnDownloads; "back" -> R.id.btnBack; "forward" -> R.id.btnForward; "home" -> R.id.btnHome
            "search" -> R.id.btnSearchBar; "newtab" -> R.id.btnNewTab; "reload" -> R.id.btnReloadBar; "bookmarks" -> R.id.btnBookmarks
            else -> R.id.btnMenuBar
        }
        b.scaleType = ImageView.ScaleType.CENTER
        b.contentDescription = Toolbars.NAMES[key]
        b.layoutParams = lp
        if (key == "home") b.setOnLongClickListener { v ->
            if (HomeNet.servers(prefs).isEmpty() && !prefs.syncConfigured) return@setOnLongClickListener false
            val m = PopupMenu(this, v)
            m.menu.add(0, 1, 0, if (prefs.homeNetwork) "Turn home network off" else "Turn home network on")
            m.setOnMenuItemClickListener { toggleHomeNet(); true }
            m.show(); true
        }
        b.setOnClickListener {
            when (key) {
                "downloads" -> startActivity(Intent(this, ItemsActivity::class.java).putExtra("mode", "downloads"))
                "back" -> goBack()
                "forward" -> cur()?.let { t -> if (!t.home && t.web.canGoForward()) t.web.goForward() }
                "home" -> goHome()
                "search" -> { hideSwitcher(); urlBar.requestFocus(); urlBar.selectAll()
                    (getSystemService(INPUT_METHOD_SERVICE) as android.view.inputmethod.InputMethodManager).showSoftInput(urlBar, 0) }
                "newtab" -> { hideSwitcher(); newTab(null) }
                "reload" -> cur()?.let { t -> if (!t.home) { if (progress.visibility == View.VISIBLE) t.web.stopLoading() else t.web.reload() } }
                "bookmarks" -> picker.launch(Intent(this, BookmarksActivity::class.java))
                "menu" -> showMenu(it)
            }
        }
        return b
    }

    private fun toggleHomeNet() {
        if (prefs.homeNetwork) { HomeNet.turnOff(this, prefs); Toast.makeText(this, "Home network off", Toast.LENGTH_SHORT).show(); tintHome() }
        else HomeNet.turnOn(this, prefs) { err ->
            Toast.makeText(this, err ?: "Home network on", Toast.LENGTH_LONG).show(); tintHome()
        }
    }

    /** The Home button turns green while the home network is on. */
    private fun tintHome() {
        val bar = findViewById<LinearLayout>(R.id.bottomBar) ?: return
        val home = bar.findViewWithTag<View>("home") as? ImageView ?: return
        if (prefs.homeNetwork) home.imageTintList = android.content.res.ColorStateList.valueOf(android.graphics.Color.parseColor("#22C55E"))
    }

    private fun buildBottomBar() {
        val bar = findViewById<LinearLayout>(R.id.bottomBar)
        val keys = Toolbars.keys(prefs)
        barSignature = keys.joinToString(",")
        bar.removeAllViews()
        for (k in keys) bar.addView(barButton(k))
        IconStyle.apply(this, onWallpaper)
        tintHome()
    }

    private fun serverApi() = Api(prefs.server, prefs.token, prefs.device)

    /** Moves this phone to another profile of the account: its data replaces what is shown here. */
    private fun switchTo(id: Int, name: String, color: String, avatar: String) {
        val app = applicationContext
        Toast.makeText(this, "Switching to $name…", Toast.LENGTH_SHORT).show()
        Thread {
            try {
                val sw = serverApi().request("POST", "/api/switch", org.json.JSONObject().put("profile", id).put("device", prefs.device))
                // under the sync lock, so a sync that is still running cannot write the old profile's data into the new one
                synchronized(Sync) {
                    Store.resetAll(); Settings.reset(); Vault.forgetLocal(app)
                    prefs.bmRev = 0; prefs.histRev = 0; prefs.otherTabs = "[]"; prefs.lookHash = ""
                    prefs.token = sw.getString("token")
                    prefs.profileId = sw.getJSONObject("profile").get("id").toString()
                    prefs.dataOwner = prefs.server.trimEnd('/') + "|" + prefs.profileId; prefs.verifiedToken = prefs.token
                    prefs.profileName = name; prefs.profileColor = color; prefs.profileAvatar = avatar
                }
                ui.post { syncNow(true); recreate() }
            } catch (e: Exception) { ui.post { Toast.makeText(this, "Could not switch: ${e.message}", Toast.LENGTH_LONG).show() } }
        }.start()
    }

    /** Runs a profile change on the server, then reopens the list (or runs [then] with the answer). */
    private fun profileCall(path: String, body: org.json.JSONObject, ok: (org.json.JSONObject) -> Unit = { showProfiles() }) {
        Thread {
            try { val r = serverApi().request("POST", path, body); ui.post { ok(r) } }
            catch (e: Exception) { ui.post { Toast.makeText(this, e.message?.substringAfter(": ") ?: "Failed", Toast.LENGTH_LONG).show() } }
        }.start()
    }

    /** Lists the profiles on the server: tap one to switch, the dots rename or delete it, and a new one can be added. */
    private fun showProfiles() {
        Thread {
            val res = try { serverApi().request("GET", "/api/profiles") } catch (e: Exception) { null }
            ui.post {
                val arr = res?.optJSONArray("profiles")
                if (arr == null) { Toast.makeText(this, "Could not reach the server", Toast.LENGTH_LONG).show(); return@post }
                val box = LinearLayout(this); box.orientation = LinearLayout.VERTICAL; box.setPadding(dp(8), dp(8), dp(8), dp(8))
                val dlg = androidx.appcompat.app.AlertDialog.Builder(this).setTitle("Profiles").setView(box).setNegativeButton("Close", null).create()
                val count = arr.length()
                for (i in 0 until count) {
                    val o = arr.getJSONObject(i)
                    val id = o.optInt("id"); val name = o.optString("name"); val cur = o.optBoolean("current")
                    val color = o.optString("color"); val avatar = o.optString("avatar")
                    if (cur) { prefs.profileName = name; prefs.profileColor = color; prefs.profileAvatar = avatar }
                    val r = LinearLayout(this); r.orientation = LinearLayout.HORIZONTAL; r.gravity = Gravity.CENTER_VERTICAL; r.setPadding(dp(8), 0, dp(0), 0)
                    r.foreground = TypedValueHolder.selectable(this)
                    val av = ImageView(this); av.setImageDrawable(Avatars.make(this, name, color, avatar, dp(40)))
                    r.addView(av, LinearLayout.LayoutParams(dp(40), dp(40)))
                    val tv = TextView(this); tv.text = name; tv.textSize = 16f; tv.setTextColor(tc(R.attr.mbText)); tv.setPadding(dp(14), 0, 0, 0)
                    r.addView(tv, LinearLayout.LayoutParams(0, -2, 1f))
                    if (cur) { val ck = TextView(this); ck.text = "Current"; ck.textSize = 13f; ck.setTextColor(tc(R.attr.mbAccent)); r.addView(ck) }
                    val more = ImageButton(this); more.setImageResource(R.drawable.ic_more); more.imageTintList = tcl(R.attr.mbMuted); more.background = TypedValueHolder.selectable(this)
                    more.contentDescription = "Manage $name"
                    more.setOnClickListener {
                        val opts = arrayOf("Rename", "Delete…")
                        androidx.appcompat.app.AlertDialog.Builder(this).setTitle(name).setItems(opts) { _, k ->
                            if (k == 0) promptFields(this, "Rename profile", listOf("Name"), listOf(name), "Rename") { v ->
                                if (v[0].isNotBlank()) { dlg.dismiss(); profileCall("/api/profiles/$id/rename", org.json.JSONObject().put("name", v[0])) { if (cur) prefs.profileName = v[0].trim(); showProfiles() } }
                            } else if (count <= 1) Toast.makeText(this, "You cannot delete your only profile", Toast.LENGTH_LONG).show()
                            else promptFields(this, "Delete “$name”?", listOf("Type the profile name to confirm. Its bookmarks, history, passwords and settings are deleted from the server for good."), listOf(""), "Delete") { v ->
                                if (v[0].trim() != name) { Toast.makeText(this, "The name did not match", Toast.LENGTH_LONG).show(); return@promptFields }
                                dlg.dismiss()
                                profileCall("/api/profiles/$id/delete", org.json.JSONObject().put("confirm", name)) {
                                    if (cur) {
                                        // the profile this phone was on is gone: move to another one
                                        var next: org.json.JSONObject? = null
                                        for (j in 0 until count) { val c = arr.getJSONObject(j); if (c.optInt("id") != id) { next = c; break } }
                                        if (next != null) switchTo(next.optInt("id"), next.optString("name"), next.optString("color"), next.optString("avatar"))
                                    } else showProfiles()
                                }
                            }
                        }.show()
                    }
                    r.addView(more, LinearLayout.LayoutParams(dp(44), dp(44)))
                    r.setOnClickListener {
                        if (cur) { dlg.dismiss(); return@setOnClickListener }
                        androidx.appcompat.app.AlertDialog.Builder(this).setTitle("Switch to “$name”?")
                            .setMessage("This phone will show that profile's bookmarks, history, tabs, settings and passwords. Nothing is lost: the profile you leave stays on the server.")
                            .setNegativeButton("Cancel", null)
                            .setPositiveButton("Switch") { _, _ -> dlg.dismiss(); switchTo(id, name, color, avatar) }.show()
                    }
                    box.addView(r, LinearLayout.LayoutParams(-1, dp(56)))
                }
                // add a profile
                val add = LinearLayout(this); add.orientation = LinearLayout.HORIZONTAL; add.gravity = Gravity.CENTER_VERTICAL; add.setPadding(dp(8), 0, dp(8), 0)
                add.foreground = TypedValueHolder.selectable(this)
                val plus = ImageView(this); plus.setImageResource(R.drawable.ic_add); plus.imageTintList = tcl(R.attr.mbAccent)
                add.addView(plus, LinearLayout.LayoutParams(dp(40), dp(24)))
                val at = TextView(this); at.text = "New profile"; at.textSize = 16f; at.setTextColor(tc(R.attr.mbAccent)); at.setPadding(dp(14), 0, 0, 0); add.addView(at)
                add.setOnClickListener {
                    promptFields(this, "New profile", listOf("Name"), listOf(""), "Create") { v ->
                        if (v[0].isNotBlank()) { dlg.dismiss(); profileCall("/api/profiles", org.json.JSONObject().put("name", v[0])) { showProfiles() } }
                    }
                }
                box.addView(add, LinearLayout.LayoutParams(-1, dp(56)))
                dlg.show()
            }
        }.start()
    }

    /** Profiles of a Google Drive / OneDrive account: tap to switch, or make a new one. */
    private fun showCloudProfiles() {
        if (!prefs.cloudReady) { startActivity(Intent(this, SettingsActivity::class.java)); return }
        Toast.makeText(this, "Looking for profiles…", Toast.LENGTH_SHORT).show()
        Thread {
            val list = try { Cloud.listProfiles(prefs) } catch (e: Exception) { null }
            ui.post {
                if (list == null) { Toast.makeText(this, "Could not reach ${Cloud.label(prefs.cloudBackend)}", Toast.LENGTH_LONG).show(); return@post }
                val slugs = list.keys.toList()
                val labels = slugs.map { (list[it] ?: it) + if (it == prefs.cloudProfile) "  (current)" else "" } + "New profile…"
                androidx.appcompat.app.AlertDialog.Builder(this).setTitle("Profiles").setItems(labels.toTypedArray()) { _, w ->
                    if (w == slugs.size) {
                        promptFields(this, "New profile", listOf("Name"), listOf(""), "Create") { v ->
                            val nm = v[0].trim(); val sl = Cloud.slug(nm)
                            if (sl.isEmpty()) Toast.makeText(this, "Use letters or numbers in the name", Toast.LENGTH_LONG).show() else switchCloud(sl, nm)
                        }
                    } else if (slugs[w] != prefs.cloudProfile) switchCloud(slugs[w], list[slugs[w]] ?: slugs[w])
                }.setNegativeButton("Close", null).show()
            }
        }.start()
    }

    private fun switchCloud(slug: String, name: String) {
        val app = applicationContext
        Toast.makeText(this, "Switching to $name…", Toast.LENGTH_SHORT).show()
        Thread {
            synchronized(Sync) {
                Store.resetAll(); Settings.reset(); Vault.forgetLocal(app)
                prefs.otherTabs = "[]"; prefs.lookHash = ""
                Cloud.useProfile(prefs, slug, name)
            }
            ui.post { syncNow(true); recreate() }
        }.start()
    }

    private fun showMenu(anchor: View) {
        val t = cur()
        // remember what is selected on the page now: opening the menu can clear the selection
        lastSelection = ""
        if (t != null && !t.home) t.web.evaluateJavascript("(function(){return String(window.getSelection())})()") {
            lastSelection = try { org.json.JSONArray("[" + (it ?: "\"\"") + "]").getString(0).trim() } catch (e: Exception) { "" }
        }
        val pop = android.widget.PopupWindow(this)
        fun go(action: () -> Unit): () -> Unit = { pop.dismiss(); action() }
        fun need(action: (Tab) -> Unit): () -> Unit = go {
            if (t != null && !t.home) action(t) else Toast.makeText(this, "Open a web page first", Toast.LENGTH_SHORT).show()
        }

        val card = LinearLayout(this)
        card.orientation = LinearLayout.VERTICAL
        val bg = android.graphics.drawable.GradientDrawable()
        bg.cornerRadius = dp(22).toFloat(); bg.setColor(tc(R.attr.mbCard)); bg.setStroke(dp(1), tc(R.attr.mbLine))
        card.background = bg
        card.setPadding(dp(8), dp(10), dp(8), dp(10))

        // who is signed in: the profile picture from the desktop browser, tap to change profile
        if (prefs.cloudBackend.isEmpty() && prefs.syncConfigured) {
            val who = LinearLayout(this)
            who.orientation = LinearLayout.HORIZONTAL; who.gravity = Gravity.CENTER_VERTICAL
            who.setPadding(dp(10), dp(4), dp(10), dp(8))
            who.foreground = TypedValueHolder.selectable(this)
            val name = prefs.profileName.ifBlank { "Profile" }
            val av = ImageView(this); av.setImageDrawable(Avatars.make(this, name, prefs.profileColor, prefs.profileAvatar, dp(40)))
            who.addView(av, LinearLayout.LayoutParams(dp(40), dp(40)))
            val col = LinearLayout(this); col.orientation = LinearLayout.VERTICAL; col.setPadding(dp(12), 0, 0, 0)
            val n1 = TextView(this); n1.text = name; n1.textSize = 16f; n1.setTextColor(tc(R.attr.mbText)); n1.setTypeface(null, android.graphics.Typeface.BOLD)
            val n2 = TextView(this); n2.text = "Switch profile"; n2.textSize = 13f; n2.setTextColor(tc(R.attr.mbMuted))
            col.addView(n1); col.addView(n2)
            who.addView(col, LinearLayout.LayoutParams(0, -2, 1f))
            who.setOnClickListener { pop.dismiss(); showProfiles() }
            card.addView(who, LinearLayout.LayoutParams(-1, -2))
        }
        else if (prefs.cloudBackend.isNotEmpty()) {
            // syncing through Google Drive / OneDrive: there are no server profiles to switch between, so the row opens the sync settings instead
            val who = LinearLayout(this)
            who.orientation = LinearLayout.HORIZONTAL; who.gravity = Gravity.CENTER_VERTICAL
            who.setPadding(dp(10), dp(4), dp(10), dp(8))
            who.foreground = TypedValueHolder.selectable(this)
            val name = if (prefs.cloudProfile.isEmpty()) "Main" else prefs.profileName.ifBlank { prefs.cloudProfile }
            val av = ImageView(this); av.setImageDrawable(Avatars.make(this, name, prefs.profileColor, prefs.profileAvatar, dp(40)))
            who.addView(av, LinearLayout.LayoutParams(dp(40), dp(40)))
            val col = LinearLayout(this); col.orientation = LinearLayout.VERTICAL; col.setPadding(dp(12), 0, 0, 0)
            val n1 = TextView(this); n1.text = name; n1.textSize = 16f; n1.setTextColor(tc(R.attr.mbText)); n1.setTypeface(null, android.graphics.Typeface.BOLD)
            val n2 = TextView(this); n2.text = if (prefs.cloudReady) "Switch profile · " + Cloud.label(prefs.cloudBackend) else "Finish setting up sync"; n2.textSize = 13f; n2.setTextColor(tc(R.attr.mbMuted))
            col.addView(n1); col.addView(n2)
            who.addView(col, LinearLayout.LayoutParams(0, -2, 1f))
            who.setOnClickListener { pop.dismiss(); showCloudProfiles() }
            card.addView(who, LinearLayout.LayoutParams(-1, -2))
        }

        // quick row: back, home, forward, bookmark, reload
        val quick = LinearLayout(this)
        quick.orientation = LinearLayout.HORIZONTAL
        quick.gravity = Gravity.CENTER
        fun circle(icon: Int, desc: String, on: Boolean, action: () -> Unit) {
            val b = ImageButton(this)
            val g = android.graphics.drawable.GradientDrawable(); g.shape = android.graphics.drawable.GradientDrawable.OVAL; g.setColor(tc(R.attr.mbPill))
            b.background = g; b.setImageResource(icon); b.imageTintList = tcl(R.attr.mbText); b.contentDescription = desc
            b.alpha = if (on) 1f else 0.4f
            b.setOnClickListener { if (on) go(action)() }
            val lp = LinearLayout.LayoutParams(dp(44), dp(44)); lp.setMargins(dp(4), 0, dp(4), 0)
            quick.addView(b, lp)
        }
        val onPage = t != null && !t.home
        circle(R.drawable.ic_back, "Back", t != null && (!t.home || t.returnUrl.isNotEmpty())) { goBack() }
        circle(R.drawable.ic_home, "Home", true) { goHome() }
        circle(R.drawable.ic_forward, "Forward", onPage && t!!.web.canGoForward()) { t?.let { if (it.web.canGoForward()) it.web.goForward() } }
        circle(R.drawable.ic_star, "Add page to…", onPage) { addPageTo() }
        circle(R.drawable.ic_reload, "Reload", onPage) { t?.web?.reload() }
        card.addView(quick, LinearLayout.LayoutParams(-1, -2).also { it.bottomMargin = dp(6) })

        val list = LinearLayout(this)
        list.orientation = LinearLayout.VERTICAL
        fun row(icon: Int, label: String, action: () -> Unit) {
            val r = LinearLayout(this)
            r.orientation = LinearLayout.HORIZONTAL; r.gravity = Gravity.CENTER_VERTICAL
            r.setPadding(dp(12), 0, dp(12), 0)
            val tv = TypedValueHolder.selectable(this); r.foreground = tv
            val ic = ImageView(this); ic.setImageResource(icon); ic.imageTintList = tcl(R.attr.mbMuted)
            r.addView(ic, LinearLayout.LayoutParams(dp(24), dp(24)))
            val l = TextView(this); l.text = label; l.textSize = 16f; l.setTextColor(tc(R.attr.mbText)); l.setPadding(dp(16), 0, 0, 0)
            r.addView(l)
            r.setOnClickListener { action() }
            list.addView(r, LinearLayout.LayoutParams(-1, dp(48)))
        }
        fun divider() {
            val d = View(this); d.setBackgroundColor(tc(R.attr.mbLine))
            list.addView(d, LinearLayout.LayoutParams(-1, dp(1)).also { it.setMargins(dp(12), dp(6), dp(12), dp(6)) })
        }
        row(R.drawable.ic_add, "New tab", go { newTab(null) })
        row(R.drawable.ic_ghost, "New private tab", go { newTab(null, true) })
        divider()
        row(R.drawable.ic_bookmarks, "Bookmarks", go { picker.launch(Intent(this, BookmarksActivity::class.java)) })
        row(R.drawable.ic_history, "History", go { picker.launch(Intent(this, HistoryActivity::class.java)) })
        row(R.drawable.ic_download, "Downloads", go { startActivity(Intent(this, ItemsActivity::class.java).putExtra("mode", "downloads")) })
        row(R.drawable.ic_devices, "Other devices", go { picker.launch(Intent(this, ItemsActivity::class.java).putExtra("mode", "devices")) })
        row(R.drawable.ic_key, "Passwords", go { picker.launch(Intent(this, PasswordsActivity::class.java)) })
        divider()
        row(R.drawable.ic_desktop, (if (t?.desktop == true) "✓ " else "") + "Desktop site", need { tab -> tab.desktop = !tab.desktop; if (!tab.home) prefs.setSiteMode(Thumbs.hostOf(tab.url), if (tab.desktop) "d" else "m"); applyUa(tab); tab.web.reload() })
        if (t != null && !t.home && prefs.blockTrackers) {
            val off = prefs.blockerOff(Thumbs.hostOf(t.url))
            row(R.drawable.ic_shield, if (off) "Blocking: off for this site" else "Blocking: on for this site", need { tab -> prefs.setBlockerOff(Thumbs.hostOf(tab.url), !off); tab.web.reload() })
        }
        if (t != null && !t.home && prefs.blockTrackers) row(R.drawable.ic_shield, "Blocked on this page", need { tab ->
            val b = tab.blocked.toList()
            val hid = tab.hiddenCss.trim()
            val text = "Blocked requests (" + b.size + "):\n" + (if (b.isEmpty()) "none" else b.joinToString("\n")) +
                "\n\nHidden page elements:\n" + (if (hid.isEmpty()) "none" else hid.take(1500))
            androidx.appcompat.app.AlertDialog.Builder(this).setTitle(Thumbs.hostOf(tab.url)).setMessage(text)
                .setPositiveButton("Copy") { _, _ -> (getSystemService(CLIPBOARD_SERVICE) as android.content.ClipboardManager).setPrimaryClip(android.content.ClipData.newPlainText("blocked", text)) }
                .setNegativeButton("Close", null).show()
        })
        if (HomeNet.servers(prefs).isNotEmpty() || prefs.syncConfigured) row(R.drawable.ic_devices, if (prefs.homeNetwork) "Home network: on" else "Home network: off", go { toggleHomeNet() })
        if (prefs.beta && t != null && !t.home) row(R.drawable.ic_devices, if (caster?.connected == true) "Casting…" else "Cast…", need { tab -> castAction(tab) })
        if (t != null && !t.home) row(R.drawable.ic_reader, if (t.readerOn) "Close reader view" else "Reader view", need { tab -> toggleReader(tab) })
        row(R.drawable.ic_search, "Find in page", need { openFind() })
        row(R.drawable.ic_translate, "Translate page", need { tab -> newTab(Translate.pageUrl(tab.url, prefs.translateLang)) })
        row(R.drawable.ic_translate, "Translate text", go {
            if (lastSelection.isNotEmpty()) newTab(Translate.textUrl(lastSelection, prefs.translateLang))
            else promptFields(this, "Translate text", listOf("Type or paste text (or select some on a page first)"), listOf(""), "Translate") { v ->
                if (v[0].isNotBlank()) newTab(Translate.textUrl(v[0], prefs.translateLang))
            }
        })
        row(R.drawable.ic_key, "Fill login", go { fillLogin() })
        row(R.drawable.ic_share, "Share page", need { tab -> startActivity(Intent.createChooser(
            Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, tab.url), "Share")) })
        divider()
        row(R.drawable.ic_sync, "Sync now", go {
            // not signed in to a server yet: go to where that's set up
            if (prefs.syncConfigured) syncNow(true) else startActivity(Intent(this, SettingsActivity::class.java).putExtra("page", "data"))
        })
        row(R.drawable.ic_settings, "Settings", go { startActivity(Intent(this, SettingsActivity::class.java)) })

        val top = findViewById<View>(R.id.topBar)
        val loc = IntArray(2); top.getLocationOnScreen(loc)
        val y = loc[1] + top.height
        val maxH = resources.displayMetrics.heightPixels - y - dp(80)
        val scroll = object : android.widget.ScrollView(this) {
            override fun onMeasure(w: Int, h: Int) = super.onMeasure(w, android.view.View.MeasureSpec.makeMeasureSpec(maxH, android.view.View.MeasureSpec.AT_MOST))
        }
        scroll.isVerticalScrollBarEnabled = false
        scroll.addView(list)
        card.addView(scroll, LinearLayout.LayoutParams(-1, -2))

        pop.contentView = card
        pop.width = minOf(dp(300), resources.displayMetrics.widthPixels - dp(16))
        pop.height = ViewGroup.LayoutParams.WRAP_CONTENT
        pop.isFocusable = true; pop.isOutsideTouchable = true
        pop.setBackgroundDrawable(android.graphics.drawable.ColorDrawable(android.graphics.Color.TRANSPARENT))
        pop.elevation = dp(10).toFloat()
        pop.showAtLocation(window.decorView, Gravity.TOP or Gravity.END, dp(8), y)
    }

    private fun syncNow(verbose: Boolean) {
        if (!prefs.syncConfigured) {
            if (verbose) Toast.makeText(this, "Set up a sync server in Settings first", Toast.LENGTH_LONG).show()
            return
        }
        val open = tabs.filter { !it.home && !it.priv }.map { it.url to it.title }
        Sync.runAsync(this, { open }) { msg ->
            ui.post {
                if (verbose || (msg != "Synced" && msg != Sync.OFFLINE)) Toast.makeText(this, msg, Toast.LENGTH_LONG).show()
                if (prefs.themeId != appliedTheme) { recreate(); return@post }   // a theme that came down from the server
                applyLogo()
                if (barSignature != Toolbars.keys(prefs).joinToString(",")) buildBottomBar()
                applyWallpaper()
                if (cur()?.home == true) startPage.refresh()
                updateChrome()
            }
        }
    }

    private fun applyLogo() {
        val v = findViewById<ImageView>(R.id.appLogo)
        val r = AppIcon.current(this).logo
        if (r != null) v.setImageResource(r) else v.setImageResource(R.mipmap.ic_launcher)
    }

    private var appliedUa = ""

    override fun onResume() {
        super.onResume()
        PlaybackService.stopper = { runOnUiThread { tabs.forEach { it.web.evaluateJavascript("document.querySelectorAll('audio,video').forEach(function(m){try{m.pause()}catch(e){}})", null) } } }
        applyLogo()
        HomeNet.apply(this, prefs)
        if (barSignature != Toolbars.keys(prefs).joinToString(",")) buildBottomBar()
        applyWallpaper()
        if (appliedUa != prefs.uaMode) {
            val first = appliedUa.isEmpty()
            appliedUa = prefs.uaMode
            if (!first) { tabs.forEach { applyUa(it) }; cur()?.let { if (!it.home) it.web.reload() } }
        }
    }
}

/** The WebView's stock user agent, read once without needing a live WebView on the UI path. */
object WebSettingsDefault {
    private var ua: String? = null
    fun mobile(ctx: android.content.Context): String =
        ua ?: android.webkit.WebSettings.getDefaultUserAgent(ctx).also { ua = it }
}

/** The system's ripple for a tappable row. */
object TypedValueHolder {
    fun selectable(ctx: android.content.Context): android.graphics.drawable.Drawable? {
        val tv = android.util.TypedValue()
        ctx.theme.resolveAttribute(android.R.attr.selectableItemBackground, tv, true)
        return androidx.core.content.ContextCompat.getDrawable(ctx, tv.resourceId)
    }
}

/** The QR scanner screen, kept upright (the library's own screen forces landscape). */
class PortraitCapture : com.journeyapps.barcodescanner.CaptureActivity()
