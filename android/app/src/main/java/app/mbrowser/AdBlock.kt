package app.mbrowser

import android.content.Context
import java.io.File
import java.net.HttpURLConnection
import java.net.URL

/**
 * Ad blocking with the standard filter lists (EasyList, EasyPrivacy, uBlock filters).
 * Network rules (||host^, /path patterns, $third-party, $script, $domain=, @@ exceptions) drop requests,
 * and element-hiding rules (##.selector) are turned into CSS that is added to each page.
 * Until the lists are loaded, the small built-in domain list in [Blocker] is used.
 */
object AdBlock {
    private val LISTS = listOf(
        "https://easylist.to/easylist/easylist.txt" to "easylist.txt",
        "https://easylist.to/easylist/easyprivacy.txt" to "easyprivacy.txt",
        "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/filters.txt" to "ublock.txt",
        // uBlock keeps many site fixes (APKMirror's included) in yearly files next to filters.txt
        "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/filters-2024.txt" to "ublock-2024.txt",
        "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/filters-2025.txt" to "ublock-2025.txt",
        "https://raw.githubusercontent.com/uBlockOrigin/uAssets/master/filters/filters-2026.txt" to "ublock-2026.txt",
    )
    /** Page scripts to neutralise before they run (uBlock's `+js(rmnt, script, needle)`), for sites whose anti-ad-blocker
     *  locks up the page; used until the lists that carry the rule are downloaded. */
    private val BUILTIN_DEFUSE = mapOf("apkmirror.com" to listOf("document.createTextNode"))
    private const val MAX_AGE_MS = 3L * 24 * 3600 * 1000

    const val T_SCRIPT = 1; const val T_IMAGE = 2; const val T_STYLE = 4; const val T_XHR = 8; const val T_SUBDOC = 16
    const val T_MEDIA = 32; const val T_FONT = 64; const val T_OBJECT = 128; const val T_PING = 256; const val T_WS = 512; const val T_OTHER = 1024

    @Volatile private var engine: Engine? = null
    @Volatile var status: String = "Using the small built-in list"
    @Volatile private var busy = false

    // ---------- rules ----------
    private class Rule(
        val pattern: String, val hostAnchor: Boolean, val startAnchor: Boolean, val endAnchor: Boolean,
        val third: Int, val types: Int, val notTypes: Int, val domIn: List<String>, val domOut: List<String>,
        val pure: Boolean,
    ) {
        private var rx: Regex? = null
        fun regex(): Regex {
            rx?.let { return it }
            val sb = StringBuilder()
            if (hostAnchor) sb.append("^[a-z][a-z0-9+.-]*://(?:[^/?#]*\\.)?") else if (startAnchor) sb.append("^")
            for (ch in pattern) {
                when {
                    ch == '*' -> sb.append(".*")
                    ch == '^' -> sb.append("(?:[^a-z0-9_.%-]|$)")
                    ch.isLetterOrDigit() -> sb.append(ch)
                    else -> sb.append('\\').append(ch)
                }
            }
            if (endAnchor) sb.append('$')
            val r = Regex(sb.toString())
            rx = r
            return r
        }
    }

    private class Index {
        val hosts = HashSet<String>()   // plain "||host^" rules with no options: most of the lists, kept as bare host names to save memory
        val byHost = HashMap<String, MutableList<Rule>>()
        val byToken = HashMap<String, MutableList<Rule>>()
        val loose = ArrayList<Rule>()
        var count = 0
    }

    private class Engine(val block: Index, val allow: Index, val generic: HashMap<String, MutableList<String>>,
                         val always: List<String>, val byDomain: HashMap<String, MutableList<Pair<String, List<String>>>>,
                         val exceptions: HashMap<String, MutableList<String>>, val hideCount: Int,
                         val noGeneric: Set<String>, val noHide: Set<String>, val defuse: Map<String, List<String>>)

    // ---------- parsing ----------
    private val OPT_OK = Regex("^[~a-zA-Z0-9_,=|.\\-]+$")
    private val BAD_PSEUDO = listOf(":-abp", ":has-text", ":xpath", ":matches", ":upward", ":remove", ":style", ":nth-ancestor", ":min-text", ":watch", ":contains(")
    private val TOKEN = Regex("[a-z0-9]+")
    private val HOST_PART = Regex("^[a-z0-9.-]+")
    private val SEL_KEY = Regex("^[#.][A-Za-z0-9_-]+")
    private val HIDE_EXC = Regex("^@@\\|\\|([A-Za-z0-9.-]+)\\^?\\$([a-z,~=|.0-9-]+)$")

    private fun typeBit(n: String): Int = when (n) {
        "script" -> T_SCRIPT; "image" -> T_IMAGE; "stylesheet", "css" -> T_STYLE; "xmlhttprequest", "xhr" -> T_XHR
        "subdocument", "frame" -> T_SUBDOC; "media" -> T_MEDIA; "font" -> T_FONT; "object" -> T_OBJECT
        "ping" -> T_PING; "websocket" -> T_WS; "other" -> T_OTHER; else -> 0
    }

    private fun parseNetwork(line0: String): Pair<Boolean, Rule>? {
        var l = line0
        var exception = false
        if (l.startsWith("@@")) { exception = true; l = l.substring(2) }
        if (l.length > 1 && l.startsWith("/") && l.endsWith("/")) return null   // regular expression rules: skipped
        var third = 0; var types = 0; var notTypes = 0
        val domIn = ArrayList<String>(); val domOut = ArrayList<String>()
        val dollar = l.lastIndexOf('$')
        if (dollar >= 0) {
            val opts = l.substring(dollar + 1)
            if (OPT_OK.matches(opts)) {
                l = l.substring(0, dollar)
                for (o in opts.split(',')) {
                    val neg = o.startsWith("~")
                    val n = if (neg) o.substring(1) else o
                    when {
                        n == "third-party" || n == "3p" -> third = if (neg) 2 else 1
                        n == "first-party" || n == "1p" -> third = if (neg) 1 else 2
                        n.startsWith("domain=") -> for (d in n.substring(7).split('|')) {
                            if (d.isEmpty()) continue
                            if (d.startsWith("~")) domOut.add(d.substring(1).lowercase()) else domIn.add(d.lowercase())
                        }
                        n == "important" || n == "match-case" || n == "collapse" -> {}
                        typeBit(n) != 0 -> if (neg) notTypes = notTypes or typeBit(n) else types = types or typeBit(n)
                        else -> return null   // an option this blocker doesn't understand: skip the rule rather than guess
                    }
                }
            }
        }
        var hostAnchor = false; var startAnchor = false; var endAnchor = false
        if (l.startsWith("||")) { hostAnchor = true; l = l.substring(2) }
        else if (l.startsWith("|")) { startAnchor = true; l = l.substring(1) }
        if (l.endsWith("|")) { endAnchor = true; l = l.substring(0, l.length - 1) }
        l = l.lowercase()
        if (l.isEmpty()) return null
        var pure = false
        if (hostAnchor) {
            val m = HOST_PART.find(l)
            if (m != null) {
                val rest = l.substring(m.value.length)
                pure = (rest.isEmpty() || rest == "^") && !endAnchor
            }
        }
        // most rules have no $domain=: share one empty list instead of two empty ArrayLists per rule (about 100k rules)
        return exception to Rule(l, hostAnchor, startAnchor, endAnchor, third, types, notTypes,
            if (domIn.isEmpty()) emptyList() else domIn, if (domOut.isEmpty()) emptyList() else domOut, pure)
    }

    private fun addRule(ix: Index, r: Rule) {
        ix.count++
        if (r.hostAnchor) {
            val m = HOST_PART.find(r.pattern)
            if (m != null) {
                val after = r.pattern.getOrNull(m.value.length)
                if (after == null || after == '/' || after == '^' || after == '?' || after == ':') {
                    if (r.pure && r.third == 0 && r.types == 0 && r.notTypes == 0 && r.domIn.isEmpty() && r.domOut.isEmpty()) { ix.hosts.add(m.value); return }
                    ix.byHost.getOrPut(m.value) { ArrayList(1) }.add(r); return
                }
            }
        }
        // otherwise find a whole word in the pattern that every matching address must contain
        var best: String? = null
        for (m in TOKEN.findAll(r.pattern)) {
            val s = m.range.first; val e = m.range.last + 1
            if (m.value.length < 3) continue
            val startOk = if (s == 0) (r.hostAnchor || r.startAnchor) else r.pattern[s - 1] != '*'
            val endOk = if (e >= r.pattern.length) r.endAnchor else r.pattern[e] != '*'
            if (startOk && endOk && (best == null || m.value.length > best.length)) best = m.value
        }
        if (best != null) ix.byToken.getOrPut(best) { ArrayList(1) }.add(r) else ix.loose.add(r)
    }

    private fun build(ctx: Context): Engine? {
        val dir = File(ctx.filesDir, "adblock")
        val files = LISTS.map { File(dir, it.second) }.filter { it.exists() }
        if (files.isEmpty()) return null
        val block = Index(); val allow = Index()
        val generic = HashMap<String, MutableList<String>>()
        val always = ArrayList<String>()
        val byDomain = HashMap<String, MutableList<Pair<String, List<String>>>>()
        val exceptions = HashMap<String, MutableList<String>>()
        var hides = 0
        val noGeneric = HashSet<String>(); val noHide = HashSet<String>()   // sites whose lists say: no generic hiding / no hiding at all
        val defuse = HashMap<String, MutableList<String>>()                  // site -> inline-script texts to empty before they run
        for (f in files) {
            f.bufferedReader().useLines { lines ->
                for (raw in lines) {
                    val line = raw.trim()
                    if (line.isEmpty() || line[0] == '!' || line[0] == '[') continue
                    val ex = line.indexOf("#@#")
                    if (ex >= 0 && !line.contains("#@#+js")) {
                        val sel = line.substring(ex + 3)
                        val doms = line.substring(0, ex).split(',').filter { it.isNotEmpty() }.map { it.lowercase() }
                        exceptions.getOrPut(sel) { ArrayList() }.addAll(if (doms.isEmpty()) listOf("*") else doms)
                        continue
                    }
                    if (line.contains("#?#") || line.contains("#\$#") || line.contains("#%#")) continue
                    val js = line.indexOf("##+js(")
                    if (js > 0 && line.endsWith(")")) {
                        val args = line.substring(js + 6, line.length - 1).split(", ")
                        if (args.size >= 3 && (args[0] == "rmnt" || args[0] == "remove-node-text") && args[1] == "script") {
                            val needle = args.drop(2).joinToString(", ")
                            for (d in line.substring(0, js).split(',')) if (d.isNotEmpty() && !d.startsWith("~")) defuse.getOrPut(d.lowercase()) { ArrayList() }.add(needle)
                        }
                        continue
                    }
                    val h = line.indexOf("##")
                    if (h >= 0) {
                        val sel = line.substring(h + 2)
                        if (sel.isEmpty() || sel.startsWith("+js") || BAD_PSEUDO.any { sel.contains(it) } || sel.contains('{')) continue
                        val doms = line.substring(0, h).split(',').filter { it.isNotEmpty() }.map { it.lowercase() }
                        val pos = doms.filter { !it.startsWith("~") }
                        val neg = doms.filter { it.startsWith("~") }.map { it.substring(1) }
                        hides++
                        if (pos.isEmpty()) {
                            val m = SEL_KEY.find(sel)
                            if (m != null && neg.isEmpty()) generic.getOrPut(m.value) { ArrayList() }.add(sel)
                            else if (always.size < 2000 && neg.isEmpty()) always.add(sel)
                        } else for (d in pos) byDomain.getOrPut(d) { ArrayList() }.add(sel to neg)
                        continue
                    }
                    val hm = HIDE_EXC.matchEntire(line)
                    if (hm != null) {
                        val opts = hm.groupValues[2].split(',')
                        if (opts.any { it == "elemhide" || it == "ehide" }) noHide.add(hm.groupValues[1].lowercase())
                        else if (opts.any { it == "generichide" || it == "ghide" }) noGeneric.add(hm.groupValues[1].lowercase())
                    }
                    val r = parseNetwork(line) ?: continue
                    addRule(if (r.first) allow else block, r.second)
                }
            }
        }
        return Engine(block, allow, generic, always, byDomain, exceptions, hides, noGeneric, noHide, defuse)
    }

    // ---------- matching ----------
    private fun suffixes(host: String): List<String> {
        val out = ArrayList<String>()
        var h = host
        while (true) {
            out.add(h)
            val i = h.indexOf('.')
            if (i < 0 || i == h.length - 1) break
            h = h.substring(i + 1)
        }
        return out
    }

    /** Texts of inline page scripts to neutralise on [host] (see BUILTIN_DEFUSE). */
    fun scriptDefuse(host: String): List<String> {
        val e = engine
        val out = LinkedHashSet<String>()
        for (s in suffixes(host.lowercase().removePrefix("www."))) {
            e?.defuse?.get(s)?.let { out.addAll(it) }
            BUILTIN_DEFUSE[s]?.let { out.addAll(it) }
        }
        return out.toList()
    }

    /** The registrable part of a host ("m.youtube.com" -> "youtube.com"), to tell one site from another. */
    fun siteOf(host: String): String = regDomain(host.lowercase().removeSuffix("."))

    private fun regDomain(host: String): String {
        val l = host.split('.')
        if (l.size <= 2) return host
        val tld = l.last(); val sld = l[l.size - 2]
        val n = if (tld.length == 2 && sld in setOf("co", "com", "org", "net", "gov", "ac", "edu")) 3 else 2
        return l.takeLast(n).joinToString(".")
    }

    private fun matchesDomains(r: Rule, pageHost: String): Boolean {
        if (r.domIn.isEmpty() && r.domOut.isEmpty()) return true
        val sfx = suffixes(pageHost)
        if (r.domOut.any { it in sfx }) return false
        return r.domIn.isEmpty() || r.domIn.any { it in sfx }
    }

    private fun applies(r: Rule, type: Int, third: Boolean, pageHost: String): Boolean {
        if (r.third == 1 && !third) return false
        if (r.third == 2 && third) return false
        if (r.types != 0 && (type == 0 || r.types and type == 0)) return false
        if (r.notTypes != 0 && type != 0 && r.notTypes and type != 0) return false
        return matchesDomains(r, pageHost)
    }

    private fun matches(ix: Index, url: String, host: String, type: Int, third: Boolean, pageHost: String): Boolean {
        for (s in suffixes(host)) {
            if (s in ix.hosts) return true
            val l = ix.byHost[s] ?: continue
            for (r in l) if (applies(r, type, third, pageHost) && (r.pure || r.regex().containsMatchIn(url))) return true
        }
        val seen = HashSet<String>()
        for (m in TOKEN.findAll(url)) {
            val t = m.value
            if (t.length < 3 || !seen.add(t)) continue
            val l = ix.byToken[t] ?: continue
            for (r in l) if (applies(r, type, third, pageHost) && r.regex().containsMatchIn(url)) return true
        }
        for (r in ix.loose) if (applies(r, type, third, pageHost) && r.regex().containsMatchIn(url)) return true
        return false
    }

    /** True when the request should be dropped. [type] is one of the T_ values, or 0 when unknown. */
    fun shouldBlock(url: String, pageHost: String?, type: Int): Boolean {
        val e = engine
        val reqHost = try { java.net.URI(url).host?.lowercase() } catch (_: Exception) { null } ?: return false
        val page = pageHost?.lowercase() ?: ""
        if (e == null) return Blocker.shouldBlock(reqHost, page)
        val third = page.isNotEmpty() && regDomain(reqHost) != regDomain(page)
        val u = url.lowercase()
        if (e.allow.count > 0 && matches(e.allow, u, reqHost, type, third, page)) return false
        return matches(e.block, u, reqHost, type, third, page)
    }

    // ---------- hiding ----------
    /** CSS that hides ads on [host]. [first] adds the domain rules and the always-on rules; later calls only look up new ids and classes. */
    fun cosmeticCss(host: String, ids: List<String>, classes: List<String>, first: Boolean): String {
        val e = engine ?: return ""
        val h = host.lowercase()
        val sfx = suffixes(h)
        if (sfx.any { it in e.noHide }) return ""
        // sites that detect hidden ad boxes (APKMirror) are excluded from the generic rules by the lists ($generichide)
        val generic = sfx.none { it in e.noGeneric }
        val out = LinkedHashSet<String>()
        fun allowed(sel: String): Boolean {
            val ex = e.exceptions[sel] ?: return true
            return !(ex.contains("*") || ex.any { it in sfx })
        }
        if (first) {
            for (s in sfx) e.byDomain[s]?.forEach { (sel, neg) -> if (neg.none { it in sfx } && allowed(sel)) out.add(sel) }
            if (generic) for (sel in e.always) if (allowed(sel)) out.add(sel)
        }
        if (generic) {
            for (i in ids) e.generic["#$i"]?.forEach { if (allowed(it)) out.add(it) }
            for (c in classes) e.generic[".$c"]?.forEach { if (allowed(it)) out.add(it) }
        }
        if (out.isEmpty()) return ""
        val sb = StringBuilder()
        for (sel in out) sb.append(sel).append("{display:none!important}\n")
        return sb.toString()
    }

    // ---------- lists ----------
    fun init(ctx: Context) {
        val app = ctx.applicationContext
        Thread {
            reload(app)
            updateIfStale(app)
        }.start()
    }

    // ---------- saved rule set ----------
    // Parsing ~4.5 MB of lists on every start took a few seconds of CPU on a phone, so the parsed rules are saved
    // (adblock/rules.bin) and read back while the lists are unchanged. The key is the format version plus each list's size and date.
    private const val CACHE_VERSION = 1

    private fun cacheKey(ctx: Context): String {
        val dir = File(ctx.filesDir, "adblock")
        return "v$CACHE_VERSION;" + LISTS.joinToString(";") { val f = File(dir, it.second); if (f.exists()) "${it.second}:${f.length()}:${f.lastModified()}" else "${it.second}:-" }
    }

    private fun java.io.DataOutputStream.str(v: String) { val b = v.toByteArray(Charsets.UTF_8); writeInt(b.size); write(b) }
    private fun java.io.DataInputStream.str(): String { val n = readInt(); val b = ByteArray(n); readFully(b); return String(b, Charsets.UTF_8) }
    private fun java.io.DataOutputStream.strs(v: Collection<String>) { writeInt(v.size); for (x in v) str(x) }
    private fun java.io.DataInputStream.strs(): MutableList<String> { val n = readInt(); val out = ArrayList<String>(n); repeat(n) { out.add(str()) }; return out }

    private fun writeRule(o: java.io.DataOutputStream, r: Rule) {
        o.str(r.pattern)
        o.writeByte((if (r.hostAnchor) 1 else 0) or (if (r.startAnchor) 2 else 0) or (if (r.endAnchor) 4 else 0) or (if (r.pure) 8 else 0))
        o.writeByte(r.third); o.writeInt(r.types); o.writeInt(r.notTypes); o.strs(r.domIn); o.strs(r.domOut)
    }
    private fun readRule(i: java.io.DataInputStream): Rule {
        val p = i.str(); val f = i.readByte().toInt(); val third = i.readByte().toInt(); val types = i.readInt(); val notTypes = i.readInt()
        val di = i.strs(); val dout = i.strs()
        return Rule(p, f and 1 != 0, f and 2 != 0, f and 4 != 0, third, types, notTypes,
            if (di.isEmpty()) emptyList() else di, if (dout.isEmpty()) emptyList() else dout, f and 8 != 0)
    }
    private fun writeIndex(o: java.io.DataOutputStream, ix: Index) {
        o.writeInt(ix.count); o.strs(ix.hosts)
        for (m in listOf(ix.byHost, ix.byToken)) {
            o.writeInt(m.size)
            for ((k, l) in m) { o.str(k); o.writeInt(l.size); for (r in l) writeRule(o, r) }
        }
        o.writeInt(ix.loose.size); for (r in ix.loose) writeRule(o, r)
    }
    private fun readIndex(i: java.io.DataInputStream): Index {
        val ix = Index()
        ix.count = i.readInt()
        repeat(i.readInt()) { ix.hosts.add(i.str()) }
        for (m in listOf(ix.byHost, ix.byToken)) repeat(i.readInt()) {
            val k = i.str(); val n = i.readInt(); val l = ArrayList<Rule>(n); repeat(n) { l.add(readRule(i)) }; m[k] = l
        }
        repeat(i.readInt()) { ix.loose.add(readRule(i)) }
        return ix
    }
    private fun strMap(o: java.io.DataOutputStream, m: Map<String, List<String>>) { o.writeInt(m.size); for ((k, v) in m) { o.str(k); o.strs(v) } }
    private fun strMap(i: java.io.DataInputStream): HashMap<String, MutableList<String>> { val n = i.readInt(); val m = HashMap<String, MutableList<String>>(n * 2); repeat(n) { m[i.str()] = i.strs() }; return m }

    private fun saveCache(ctx: Context, e: Engine, key: String) {
        val dir = File(ctx.filesDir, "adblock"); val tmp = File(dir, "rules.bin.tmp")
        try {
            java.io.DataOutputStream(java.io.BufferedOutputStream(tmp.outputStream(), 1 shl 16)).use { o ->
                o.str(key)
                writeIndex(o, e.block); writeIndex(o, e.allow)
                strMap(o, e.generic); o.strs(e.always)
                o.writeInt(e.byDomain.size)
                for ((k, l) in e.byDomain) { o.str(k); o.writeInt(l.size); for ((sel, neg) in l) { o.str(sel); o.strs(neg) } }
                strMap(o, e.exceptions); o.writeInt(e.hideCount); o.strs(e.noGeneric); o.strs(e.noHide); strMap(o, e.defuse)
            }
            tmp.renameTo(File(dir, "rules.bin"))
        } catch (_: Throwable) { tmp.delete() }
    }

    private fun loadCache(ctx: Context, key: String): Engine? {
        val f = File(File(ctx.filesDir, "adblock"), "rules.bin")
        if (!f.exists()) return null
        return try {
            java.io.DataInputStream(java.io.BufferedInputStream(f.inputStream(), 1 shl 16)).use { i ->
                if (i.str() != key) return null
                val block = readIndex(i); val allow = readIndex(i)
                val generic = strMap(i); val always = i.strs()
                val byDomain = HashMap<String, MutableList<Pair<String, List<String>>>>()
                repeat(i.readInt()) {
                    val k = i.str(); val n = i.readInt(); val l = ArrayList<Pair<String, List<String>>>(n)
                    repeat(n) { val sel = i.str(); val neg = i.strs(); l.add(sel to (if (neg.isEmpty()) emptyList() else neg)) }
                    byDomain[k] = l
                }
                val exceptions = strMap(i); val hides = i.readInt()
                val noGeneric = i.strs().toHashSet(); val noHide = i.strs().toHashSet(); val defuse = strMap(i)
                Engine(block, allow, generic, always, byDomain, exceptions, hides, noGeneric, noHide, defuse)
            }
        } catch (_: Throwable) { null }
    }

    private fun reload(ctx: Context, fresh: Boolean = false) {
        try {
            val key = cacheKey(ctx)
            val e = (if (fresh) null else loadCache(ctx, key)) ?: build(ctx)?.also { saveCache(ctx, it, key) }
            engine = e
            if (e != null) status = "${e.block.count + e.allow.count} blocking rules and ${e.hideCount} hiding rules" + updatedText(ctx)
        } catch (t: Throwable) { engine = null; status = "Could not read the filter lists: ${t.message}" }
    }

    private fun updatedText(ctx: Context): String {
        val f = File(File(ctx.filesDir, "adblock"), LISTS[0].second)
        if (!f.exists()) return ""
        return " · updated " + android.text.format.DateFormat.getMediumDateFormat(ctx).format(java.util.Date(f.lastModified()))
    }

    private fun updateIfStale(ctx: Context) {
        val f = File(File(ctx.filesDir, "adblock"), LISTS[0].second)
        if (!f.exists() || System.currentTimeMillis() - f.lastModified() > MAX_AGE_MS) download(ctx)
    }

    /** Downloads the lists (blocking) and reloads the rules. Returns a message. */
    fun download(ctx: Context): String {
        if (busy) return "Already updating"
        busy = true
        try {
            val dir = File(ctx.filesDir, "adblock").also { it.mkdirs() }
            var ok = 0
            for ((url, name) in LISTS) {
                try {
                    val c = URL(url).openConnection() as HttpURLConnection
                    c.connectTimeout = 15000; c.readTimeout = 60000
                    c.setRequestProperty("User-Agent", "mbrowser-android")
                    if (c.responseCode !in 200..299) { c.disconnect(); continue }
                    val tmp = File(dir, "$name.tmp")
                    c.inputStream.use { i -> tmp.outputStream().use { o -> i.copyTo(o) } }
                    c.disconnect()
                    if (tmp.length() > 10_000) { tmp.renameTo(File(dir, name)); ok++ } else tmp.delete()
                } catch (_: Exception) { }
            }
            if (ok == 0) return "Could not download the filter lists. Check your connection."
            reload(ctx, fresh = true)
            return "Filter lists updated ($ok of ${LISTS.size}). $status"
        } finally { busy = false }
    }
}
