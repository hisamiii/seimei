package com.hisamiowo.seimei

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Test

class TasksTest {
    private fun task(
        id: String,
        project: String,
        owner: String,
        state: String,
        pos: Int = 0,
        doneAt: Double? = null,
    ) =
        obj(
            "id" to id,
            "title" to "t $id",
            "project" to project,
            "owner" to owner,
            "state" to state,
            "done_at" to (doneAt ?: JSONObject.NULL),
            "worker" to JSONObject.NULL,
            "pos" to pos,
        )

    private fun project(name: String, paused: Boolean = false) =
        obj("name" to name, "color" to JSONObject.NULL, "paused" to paused)

    private val raw =
        obj(
            "projects" to
                arr(
                    project("held", true),
                    project("mine"),
                    project("work"),
                    project("busy"),
                    project("asky"),
                    project("over"),
                    project("empty"),
                ),
            "tasks" to
                arr(
                    task("t1", "held", "mc", "open"),
                    task("t2", "mine", "you", "open", 1),
                    task("t3", "mine", "you", "open", 2),
                    task("#3", "work", "dev", "open", 3),
                    task("#4", "busy", "dev", "open", 2),
                    task("#5", "busy", "kernel", "running", 1)
                        .put(
                            "steps",
                            arr(
                                obj("id" to "1", "title" to "a", "state" to "completed"),
                                obj("id" to "2", "title" to "b", "state" to "in_progress"),
                                obj("id" to "3", "title" to "c", "state" to "pending"),
                            ),
                        ),
                    task("#6", "busy", "dev", "done", doneAt = 10.0),
                    task("#7", "busy", "dev", "done", doneAt = 20.0),
                    task("#8", "over", "dev", "done", doneAt = 5.0),
                    task("#9", "asky", "gentoo", "asks", 1),
                    task("#10", "asky", "gentoo", "review", 2),
                ),
        )

    @Test
    fun projectsInOrder() {
        val b = board(raw)
        assertEquals(listOf("asky", "busy", "held", "mine", "work"), b.projects.map { it.name })
        assertEquals(listOf("over"), b.folded)
        assertEquals(3, b.done.size)
        val busy = b.projects.first { it.name == "busy" }
        assertEquals(listOf("#5", "#4"), busy.live.map { it.id })
        assertEquals(listOf("#10", "#9"), b.projects.first { it.name == "asky" }.live.map { it.id })
        assertEquals(listOf("#7", "#6"), busy.done.map { it.id })
    }

    @Test
    fun staleParkedItems() {
        val at = 1_000_000.0
        val old = at - 4.5 * 86400
        val cases =
            listOf(
                Triple(
                    task("a", "work", "dev", "paused").put("since", old).put("updated", old),
                    emptySet<String>(),
                    4,
                ),
                Triple(
                    task("b", "held", "mc", "open").put("since", old).put("updated", old),
                    setOf("held"),
                    4,
                ),
                Triple(
                    task("c", "work", "dev", "paused").put("since", old).put("updated", at - 3600),
                    emptySet<String>(),
                    0,
                ),
                Triple(
                    task("d", "work", "dev", "running").put("since", old).put("updated", old),
                    emptySet<String>(),
                    0,
                ),
            )
        for ((t, held, want) in cases) assertEquals(want, task(t, held, at).stale)
        val held = JSONObject(raw.toString())
        held.getJSONArray("tasks").getJSONObject(0).put("since", 1.0).put("updated", 1.0)
        assertEquals(
            "untouched",
            summary(board(held).projects.first { it.name == "held" })
                .last()
                .first
                .substringBefore(" "),
        )
    }

    @Test
    fun summaries() {
        val b = board(raw)
        fun s(name: String) = summary(b.projects.first { it.name == name })
        assertEquals(listOf("1 question" to "warn", "1 review" to "warn"), s("asky"))
        assertEquals(listOf("1 running" to "run", "1 open" to ""), s("busy"))
        assertEquals(listOf("2 for you" to "warn"), s("mine"))
    }

    @Test
    fun nowView() {
        val n = now(board(raw))
        assertEquals(listOf("#9"), n.asks.map { it.id })
        assertEquals(listOf("#10"), n.review.map { it.id })
        assertEquals(listOf("t2", "t3"), n.mine.map { it.id })
        assertEquals(4, n.needs)
        assertEquals(listOf("#5"), n.running.map { it.id })
        assertEquals("b", n.running[0].current)
        assertEquals(1, n.running[0].stepsDone)
        assertEquals(listOf("#4"), n.next.map { it.id })
    }
}
