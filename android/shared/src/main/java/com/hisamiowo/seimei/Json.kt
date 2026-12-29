package com.hisamiowo.seimei

import java.io.IOException
import org.json.JSONArray
import org.json.JSONObject

fun JSONObject.str(k: String) = str(k, "")

fun JSONObject.str(k: String, def: String) = optString(k, def).let { if (it == "null") def else it }

fun JSONArray?.objects(): List<JSONObject> =
    this?.let { a -> List(a.length()) { a.getJSONObject(it) } } ?: emptyList()

fun JSONArray?.strList(): List<String> =
    this?.let { a -> List(a.length()) { a.optString(it) } }?.filter { it.isNotEmpty() }
        ?: emptyList()

fun JSONObject.obj(k: String): JSONObject = optJSONObject(k) ?: JSONObject()

fun JSONObject.arr(k: String): JSONArray = optJSONArray(k) ?: JSONArray()

fun JSONObject.merged(o: JSONObject): JSONObject =
    JSONObject().apply {
        for (k in this@merged.keys()) put(k, this@merged.get(k))
        for (k in o.keys()) put(k, o.get(k))
    }

fun JSONObject.copyWith(vararg pairs: Pair<String, Any?>): JSONObject =
    JSONObject(toString()).apply {
        for ((k, v) in pairs) if (v == null) remove(k) else put(k, v)
    }

fun errorOf(e: IOException): String =
    (e as? HttpError)
        ?.let { runCatching { JSONObject(it.body).str("error") }.getOrNull() }
        .orEmpty()
        .ifEmpty {
            if (e is HttpError) "Request failed (HTTP ${e.code})." else "Can't reach server."
        }

class JsonReader(private val o: JSONObject) {
    fun str(k: String, def: String = "") = o.str(k, def)

    fun int(k: String, def: Int = 0) = o.optInt(k, def)

    fun long(k: String, def: Long = 0L) = o.optLong(k, def)

    fun double(k: String, def: Double = 0.0) =
        o.optDouble(k, def).let { if (it.isNaN()) def else it }

    fun bool(k: String, def: Boolean = false) = o.optBoolean(k, def)

    fun obj(k: String) = o.obj(k)

    fun arr(k: String) = o.arr(k)

    fun list(k: String) = o.optJSONArray(k).objects()

    fun strList(k: String) = o.optJSONArray(k).strList()

    fun has(k: String) = o.has(k) && !o.isNull(k)

    fun putIf(k: String, v: Any?) = o.apply { if (v != null) put(k, v) }
}

data class PanelAction(
    val id: String,
    val label: String,
    val confirm: String = "",
    val style: String = "",
)

data class PanelItem(
    val id: String,
    val title: String,
    val subtitle: String = "",
    val badge: String = "",
    val active: Boolean = false,
    val meta: JSONObject = JSONObject(),
    val actions: List<PanelAction> = emptyList(),
)

data class PanelSection(val id: String, val title: String, val items: List<PanelItem> = emptyList())

data class Panel(
    val id: String,
    val title: String,
    val icon: String = "",
    val badge: String = "",
    val empty: String = "",
    val sections: List<PanelSection> = emptyList(),
    val items: List<PanelItem> = emptyList(),
    val actions: List<PanelAction> = emptyList(),
) {
    val itemCount: Int
        get() = items.size + sections.sumOf { it.items.size }
}

private fun parsePanelAction(o: JSONObject) =
    PanelAction(o.str("id"), o.str("label"), o.str("confirm"), o.str("style"))

private fun parsePanelItem(o: JSONObject) =
    PanelItem(
        id = o.str("id"),
        title = o.str("title"),
        subtitle = o.str("subtitle"),
        badge = o.str("badge"),
        active = o.optBoolean("active"),
        meta = o.obj("meta"),
        actions = o.arr("actions").objects().map(::parsePanelAction),
    )

fun parsePanels(arr: JSONArray?): List<Panel> =
    arr.objects().map { p ->
        Panel(
            id = p.str("id"),
            title = p.str("title"),
            icon = p.str("icon"),
            badge = p.str("badge"),
            empty = p.str("empty"),
            sections =
                p.arr("sections").objects().map { s ->
                    PanelSection(
                        s.str("id"),
                        s.str("title"),
                        s.arr("items").objects().map(::parsePanelItem),
                    )
                },
            items = p.arr("items").objects().map(::parsePanelItem),
            actions = p.arr("actions").objects().map(::parsePanelAction),
        )
    }

fun watchesFromPanel(panel: Panel): List<JSONObject> {
    val items =
        panel.sections.flatMap { s -> s.items.map { it to s.id } } +
            panel.items.map { it to "ping" }
    return items.map { (it, group) ->
        val m = it.meta
        JSONObject()
            .put("id", it.id)
            .put("title", it.title)
            .put("sub", it.subtitle)
            .put("group", m.str("group").ifEmpty { group })
            .put("running", m.optBoolean("running", it.active))
            .apply {
                if (m.has("at")) put("at", m.optDouble("at", 0.0))
                if (m.str("every").isNotEmpty()) put("every", m.str("every"))
            }
    }
}
