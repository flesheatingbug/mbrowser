package app.mbrowser

import android.content.Context
import android.os.Build

class Prefs(ctx: Context) {
    private val p = ctx.applicationContext.getSharedPreferences("mb", Context.MODE_PRIVATE)

    private fun str(k: String, d: String) = p.getString(k, d) ?: d
    private fun put(k: String, v: String) = p.edit().putString(k, v).apply()
    private fun int(k: String, d: Int) = p.getInt(k, d)
    private fun putI(k: String, v: Int) = p.edit().putInt(k, v).apply()
    private fun bool(k: String, d: Boolean) = p.getBoolean(k, d)
    private fun putB(k: String, v: Boolean) = p.edit().putBoolean(k, v).apply()

    // app updates
    var wallpaper: String
        get() = str("wallpaper", "none")
        set(v) = put("wallpaper", v)
    var dialStyle: String
        get() = str("dialStyle", "icons")
        set(v) = put("dialStyle", v)
    var toolbarPreset: String
        get() = str("toolbarPreset", "classic")
        set(v) = put("toolbarPreset", v)
    var toolbarCustom: String
        get() = str("toolbarCustom", "back,forward,home,tabs")
        set(v) = put("toolbarCustom", v)
    var iconStyle: String
        get() = str("iconStyle", "minimal")
        set(v) = put("iconStyle", v)
    var uaMode: String
        get() = str("uaMode", "chrome")
        set(v) = put("uaMode", v)
    var translateLang: String
        get() = str("translateLang", java.util.Locale.getDefault().language.ifEmpty { "en" })
        set(v) = put("translateLang", v)
    var updateRepo: String
        get() = str("updateRepo", "flesheatingbug/mbrowser")
        set(v) = put("updateRepo", v.trim())
    var updateToken: String
        get() = str("updateToken", "")
        set(v) = put("updateToken", v.trim())
    var updateAuto: Boolean
        get() = bool("updateAuto", true)
        set(v) = putB("updateAuto", v)
    var updateLast: Long
        get() = p.getLong("updateLast", 0L)
        set(v) { p.edit().putLong("updateLast", v).apply() }
    var updateSkipped: Int
        get() = int("updateSkipped", 0)
        set(v) = putI("updateSkipped", v)
    var updateNotified: Int
        get() = int("updateNotified", 0)
        set(v) = putI("updateNotified", v)

    // password vault sync
    var syncVault: Boolean
        get() = bool("syncVault", true)
        set(v) = putB("syncVault", v)
    // how long the password vault stays unlocked: always | app | reboot | time
    var vaultKeep: String
        get() = str("vaultKeep", "always")
        set(v) = put("vaultKeep", v)
    var vaultKeepMin: Int
        get() = int("vaultKeepMin", 60)
        set(v) = putI("vaultKeepMin", v)
    var vaultVer: Long
        get() = p.getLong("vaultVer", 0L)
        set(v) { p.edit().putLong("vaultVer", v).apply() }
    var vaultHash: String
        get() = str("vaultHash", "")
        set(v) = put("vaultHash", v)
    var vaultStatus: String
        get() = str("vaultStatus", "")
        set(v) = put("vaultStatus", v)

    // sync
    var server: String
        get() = str("server", "")
        set(v) = put("server", v.trim().trimEnd('/'))
    var token: String
        get() = str("token", "")
        set(v) = put("token", v.trim())
    var device: String
        get() = str("device", "Android ${Build.MODEL}")
        set(v) = put("device", v.trim())
    var accountUser: String
        get() = str("accountUser", "")
        set(v) = put("accountUser", v)
    var profileName: String
        get() = str("profileName", "")
        set(v) = put("profileName", v)
    var profileColor: String
        get() = str("profileColor", "")
        set(v) = put("profileColor", v)
    var profileAvatar: String
        get() = str("profileAvatar", "")
        set(v) = put("profileAvatar", v)
    /** "server|profileId" that the bookmarks, history and settings stored on this phone belong to. */
    var dataOwner: String
        get() = str("dataOwner", "")
        set(v) = put("dataOwner", v)
    /** The token whose profile has been checked against dataOwner. */
    var verifiedToken: String
        get() = str("verifiedToken", "")
        set(v) = put("verifiedToken", v)
    var profileId: String
        get() = str("profileId", "")
        set(v) = put("profileId", v)
    var autoSync: Boolean
        get() = bool("autoSync", true)
        set(v) = putB("autoSync", v)
    var syncBookmarks: Boolean
        get() = bool("syncBookmarks", true)
        set(v) = putB("syncBookmarks", v)
    var syncHistory: Boolean
        get() = bool("syncHistory", true)
        set(v) = putB("syncHistory", v)
    var syncSettings: Boolean
        get() = bool("syncSettings", true)
        set(v) = putB("syncSettings", v)
    var syncTabs: Boolean
        get() = bool("syncTabs", true)
        set(v) = putB("syncTabs", v)
    var bmRev: Long
        get() = p.getLong("bmRev", 0)
        set(v) = p.edit().putLong("bmRev", v).apply()
    var histRev: Long
        get() = p.getLong("histRev", 0)
        set(v) = p.edit().putLong("histRev", v).apply()
    var otherTabs: String
        get() = str("otherTabs", "[]")
        set(v) = put("otherTabs", v)

    // appearance: 0 system, 1 light, 2 dark
    var themeMode: Int
        get() = int("theme", 0)
        set(v) = putI("theme", v)

    // speed dial
    var dialCols: Int
        get() = int("dialCols", 3)
        set(v) = putI("dialCols", v)
    var showTitles: Boolean
        get() = bool("showTitles", true)
        set(v) = putB("showTitles", v)
    var showThumbs: Boolean
        get() = bool("showThumbs", true)
        set(v) = putB("showThumbs", v)
    var themeId: String
        get() = str("themeId", "system")
        set(v) = put("themeId", v)
    var appIcon: String
        get() = str("appIcon", "classic")
        set(v) = put("appIcon", v)
    /** Features still being tested (casting, for now). Off unless switched on in settings. */
    // Home network settings belong to the profile that is signed in, so one profile having it on never turns it on in another
    private fun pk(k: String) = k + "." + profileId.ifEmpty { "local" }
    var homeNetwork: Boolean
        get() = bool(pk("homeNet"), false)
        set(v) = putB(pk("homeNet"), v)
    var homeServers: String
        get() = str(pk("homeServers"), "[]")
        set(v) = put(pk("homeServers"), v)
    var homeRanges: String           // custom addresses for the home network, one per line (empty = the usual private ranges)
        get() = str(pk("homeRanges"), "")
        set(v) = put(pk("homeRanges"), v)
    var homeActive: String
        get() = str(pk("homeActive"), "")
        set(v) = put(pk("homeActive"), v)
    var lazyTabs: Boolean            // restored tabs load only when you open them
        get() = bool("lazyTabs", true)
        set(v) = putB("lazyTabs", v)
    var rememberEngine: Boolean      // a search engine picked under the address bar becomes the default
        get() = bool("rememberEngine", false)
        set(v) = putB("rememberEngine", v)
    var autoFillLogins: Boolean       // fill the saved login by itself when a page has one saved login
        get() = bool("autoFillLogins", false)
        set(v) = putB("autoFillLogins", v)
    /** Which password manager works in pages: both | builtin (this browser's only) | system (Android autofill service such as Bitwarden only) */
    var passwordMode: String
        get() = str("passwordMode", "both")
        set(v) = put("passwordMode", v)
    var beta: Boolean
        get() = bool("beta", false)
        set(v) = putB("beta", v)

    var hideBarsOnScroll: Boolean
        get() = bool("hideBarsOnScroll", true)
        set(v) = putB("hideBarsOnScroll", v)
    var scrollTopButton: Boolean
        get() = bool("scrollTopButton", true)
        set(v) = putB("scrollTopButton", v)
    var pullRefresh: Boolean
        get() = bool("pullRefresh", true)
        set(v) = putB("pullRefresh", v)
    // where a pull-down may start: full (anywhere), top (upper third) or bottom (lower third)
    var pullArea: String
        get() = str("pullArea", "full")
        set(v) = p.edit().putString("pullArea", v).apply()
    var showAdd: Boolean
        get() = bool("showAdd", true)
        set(v) = putB("showAdd", v)
    var defaultDialName: String
        get() = str("defaultDial", "Speed Dial")
        set(v) = put("defaultDial", v.trim().ifEmpty { "Speed Dial" })
    var extraDials: String
        get() = str("extraDials", "[]")
        set(v) = put("extraDials", v)
    var currentDial: String
        get() = str("currentDial", "")
        set(v) = put("currentDial", v)

    // browsing
    /** Sites the user chose to view as desktop ("d") or as mobile ("m") regardless of the default. */
    fun siteMode(host: String): String? = p.getString("siteMode:" + host, null)
    fun setSiteMode(host: String, mode: String?) { if (host.isBlank()) return; p.edit().apply { if (mode == null) remove("siteMode:" + host) else putString("siteMode:" + host, mode) }.apply() }
    /** Sites where the ad and tracker blocker is switched off (some players stop when their ad requests are blocked). */
    fun blockerOff(host: String): Boolean {
        if (host.isBlank()) return false
        val h = host.removePrefix("www.")
        val k = "blockerOff:" + h
        return if (p.contains(k)) p.getBoolean(k, false) else blockerOffByDefault(h)
    }
    fun setBlockerOff(host: String, off: Boolean) {
        if (host.isBlank()) return
        val h = host.removePrefix("www.")
        p.edit().apply { if (off == blockerOffByDefault(h)) remove("blockerOff:" + h) else putBoolean("blockerOff:" + h, off) }.apply()
    }
    /** Sites whose anti-ad-blocker script freezes the page when ads are blocked (uBlock defuses it with scriptlets this blocker can't run).
     *  The blocker starts off there; the per-site switch still turns it back on. */
    private fun blockerOffByDefault(h: String): Boolean = BLOCKER_OFF_SITES.any { h == it || h.endsWith(".$it") }
    private val BLOCKER_OFF_SITES = listOf("apkmirror.com")
    /** A tapped link to another site that an installed app handles (YouTube, Reddit, GitHub…) opens in that app. */
    var openInApps: Boolean
        get() = bool("openInApps", true)
        set(v) = putB("openInApps", v)
    var desktopSite: Boolean
        get() = bool("desktopSite", false)
        set(v) = putB("desktopSite", v)
    var textZoom: Int
        get() = int("textZoom", 100)
        set(v) = putI("textZoom", v)
    var hideCookies: Boolean
        get() = bool("hideCookies", false)
        set(v) = putB("hideCookies", v)

    var blockTrackers: Boolean
        get() = bool("blockTrackers", true)
        set(v) = putB("blockTrackers", v)
    var lookHash: String
        get() = str("lookHash", "")
        set(v) = put("lookHash", v)
    var firstRunDone: Boolean
        get() = bool("firstRun", false)
        set(v) = putB("firstRun", v)

    // cloud sync (Google Drive / OneDrive), see Cloud.kt
    var syncBackend: String
        get() = str("syncBackend", "server")
        set(v) = put("syncBackend", v)
    var cloudProvider: String
        get() = str("cloudProvider", "")
        set(v) = put("cloudProvider", v)
    var cloudAccess: String
        get() = str("cloudAccess", "")
        set(v) = put("cloudAccess", v)
    var cloudRefresh: String
        get() = str("cloudRefresh", "")
        set(v) = put("cloudRefresh", v)
    var cloudExpires: Long
        get() = p.getLong("cloudExpires", 0L)
        set(v) { p.edit().putLong("cloudExpires", v).apply() }
    var cloudKey: String
        get() = str("cloudKey", "")
        set(v) = put("cloudKey", v)
    var cloudGSecret: String
        get() = str("cloudGSecret", "")
        set(v) = put("cloudGSecret", v.trim())
    /** "gdrive", "onedrive", or "" when syncing with the server. */
    /** Which profile of the drive this phone syncs: "" is the main one, otherwise a slug (files are named p-<slug>-bookmarks.enc, ...). */
    var cloudProfile: String
        get() = str("cloudProfile", "")
        set(v) = put("cloudProfile", v)
    var cloudProfileNames: String
        get() = str("cloudProfileNames", "{}")
        set(v) = put("cloudProfileNames", v)
    val cloudBackend: String get() = if (syncBackend == "gdrive" || syncBackend == "onedrive") syncBackend else ""
    val cloudSignedIn: Boolean get() = cloudBackend.isNotEmpty() && cloudProvider == cloudBackend && cloudRefresh.isNotEmpty()
    val cloudReady: Boolean get() = cloudSignedIn && cloudKey.isNotEmpty()
    val syncConfigured: Boolean get() = if (cloudBackend.isNotEmpty()) cloudReady else server.isNotEmpty() && token.isNotEmpty()
}
