package com.hisamiowo.seimei

import kotlin.random.Random
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals

/** ms of noise at about [db] dBFS, as 20 ms frames. */
fun sound(ms: Int, db: Double, rnd: Random): List<ShortArray> {
    val amp = 32768 * Math.pow(10.0, db / 20) * Math.sqrt(3.0)
    return List(ms / 20) {
        ShortArray(320) { (amp * (rnd.nextDouble() * 2 - 1)).toInt().toShort() }
    }
}

fun obj(vararg kv: Pair<String, Any>): JSONObject =
    JSONObject().apply { kv.forEach { put(it.first, it.second) } }

fun arr(vararg items: Any): JSONArray = JSONArray(items.toList())

fun ev(
    id: Any?,
    type: String = "assistant",
    text: String = "x",
    t: Double = 1_800_000_000.0,
    vararg kv: Pair<String, Any>,
): JSONObject =
    obj("type" to type, "text" to text, "t" to t, *kv).apply { if (id != null) put("id", id) }

fun Chat.addAll(vararg evs: JSONObject) = evs.forEach { add(it) }

fun <T, R> checkTable(cases: List<Pair<T, R>>, format: (T) -> R) {
    for ((input, want) in cases) assertEquals(want, format(input))
}

fun <T> checkTable(cases: List<Pair<T, Double>>, delta: Double, format: (T) -> Double) {
    for ((input, want) in cases) assertEquals(want, format(input), delta)
}
