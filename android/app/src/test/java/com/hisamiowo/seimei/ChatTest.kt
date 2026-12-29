package com.hisamiowo.seimei

import androidx.compose.ui.graphics.Color
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.time.ZoneId

class ChatTest {
    private val utc = ZoneId.of("UTC")
    private var id = 0L
    private fun ev(type: String, t: Double = 1_800_000_000.0, vararg kv: Pair<String, Any>) =
        JSONObject().put("id", ++id).put("type", type).put("t", t).apply { kv.forEach { put(it.first, it.second) } }

    @Test fun toolsGroupIntoOneActivity() {
        val c = Chat(utc)
        c.add(ev("tool", kv = arrayOf("name" to "Bash", "tool_id" to "a", "summary" to "ls")))
        c.add(ev("tool", kv = arrayOf("name" to "Bash", "tool_id" to "b", "summary" to "pwd")))
        c.add(ev("tool", kv = arrayOf("name" to "Read", "tool_id" to "c", "summary" to "x")))
        c.add(ev("tool_result", kv = arrayOf("tool_id" to "a", "text" to "out", "error" to false)))
        val a = c.items.filterIsInstance<Item.Activity>().single()
        assertEquals(3, a.calls.size)
        assertEquals(false, a.calls[0].running)
        assertEquals("out", a.calls[0].out)
        assertEquals("Ran 2 commands, reading a file", activityLabel(a.calls))
        c.add(ev("assistant", kv = arrayOf("text" to "hi")))
        c.add(ev("tool", kv = arrayOf("name" to "Bash", "tool_id" to "d", "summary" to "x")))
        assertEquals(2, c.items.filterIsInstance<Item.Activity>().size)
    }

    @Test fun updatesAndReasoningFoldInsideActivity() {
        val c = Chat(utc)
        c.add(ev("update", kv = arrayOf("text" to "Checking which frames are there.")))
        c.add(ev("tool", kv = arrayOf("name" to "Bash", "tool_id" to "a", "summary" to "ls frames", "command" to "ls frames\nwc -l")))
        c.add(ev("tool_result", kv = arrayOf("tool_id" to "a", "text" to "", "error" to false)))
        c.add(ev("tool", kv = arrayOf("name" to "Bash", "tool_id" to "b", "summary" to "ls old")))
        c.add(ev("update", kv = arrayOf("text" to "Both are there.")))
        c.add(ev("tool", kv = arrayOf("name" to "Bash", "tool_id" to "c", "summary" to "mv a b")))
        c.add(ev("reasoning", kv = arrayOf("text" to "Rename done, say so.")))
        c.add(ev("assistant", kv = arrayOf("text" to "Renamed.")))
        c.add(ev("reasoning", kv = arrayOf("text" to "Only thinking here.")))
        val rows = c.items.filter { it !is Item.Day }
        assertEquals(3, rows.size)
        val first = rows[0] as Item.Activity
        assertEquals(listOf("thought", "tool", "tool", "thought", "tool", "thought"), first.steps.map {
            when (it) {
                is ActivityStep.Thought -> "thought"
                is ActivityStep.Tool -> "tool"
                is ActivityStep.WorkerNote -> "worker"
            }
        })
        assertEquals("ls frames\nwc -l", first.calls[0].command)
        assertEquals("", first.calls[0].out)
        assertEquals("Ran 2 commands, running a command", activityLabel(first.calls))
        assertEquals("Renamed.", (rows[1] as Item.Msg).text)
        val thoughtOnly = rows[2] as Item.Activity
        assertTrue(thoughtOnly.calls.isEmpty())
        assertEquals("Thought", activityLabel(thoughtOnly.calls))
    }

    @Test fun threadTagsSenderAndOffer() {
        val c = Chat(utc)
        c.add(ev("user", kv = arrayOf("text" to "reuse the sheet", "thread" to "t1", "thread_name" to "kryosheet")))
        c.add(ev("assistant", kv = arrayOf("text" to "ok")))
        val re = id
        c.add(ev("offer", kv = arrayOf("re" to re, "lane" to "c")))
        c.add(ev("user", kv = arrayOf("text" to "check the mount", "from" to "seimei")))
        val msgs = c.items.filterIsInstance<Item.Msg>()
        assertEquals("t1" to "kryosheet", msgs[0].thread to msgs[0].threadName)
        assertEquals(listOf(false, true, false), msgs.map { it.offer })
        assertEquals("seimei", msgs[2].sender)
        assertTrue(c.items.none { it is Item.Trig })
    }

    @Test fun summonToolIsSkipped() {
        val c = Chat(utc)
        c.add(ev("tool", kv = arrayOf("name" to "mcp__seimei__summon", "tool_id" to "s", "summary" to "x")))
        c.add(ev("tool", kv = arrayOf("name" to "mcp__seimei__ask", "tool_id" to "q", "summary" to "x")))
        assertTrue(c.items.none { it is Item.Activity })
    }

    @Test fun outcomeBeforeCardStillSettles() {
        val c = Chat(utc)
        c.add(JSONObject().put("id", ++id).put("type", "approval_done").put("aid", "q1").put("outcome", "denied"))
        c.add(ev("approval", kv = arrayOf("aid" to "q1", "who" to "seimei", "action" to "desktop", "target" to "x", "detail" to "d", "expires" to 1e10)))
        assertEquals("denied", c.items.filterIsInstance<Item.Approval>().single().outcome)
        assertEquals(0, c.waiting)
        c.add(ev("approval", kv = arrayOf("aid" to "q2", "who" to "seimei", "action" to "edit", "target" to "x", "detail" to "d", "expires" to 1e10)))
        assertEquals(1, c.waiting)
        assertNull(c.items.filterIsInstance<Item.Approval>().last().outcome)
        c.add(JSONObject().put("id", ++id).put("type", "approval_done").put("aid", "q2").put("outcome", "approved"))
        assertEquals("approved", c.items.filterIsInstance<Item.Approval>().last().outcome)
        assertEquals(0, c.waiting)
    }

    @Test fun secretCardCarriesWhatItAsksFor() {
        val c = Chat(utc)
        val secret = JSONObject().put("name", "ha_token").put("label", "Home Assistant token").put("reason", "for the plugin")
            .put("multiline", false).put("replaces", true)
        c.add(ev("approval", kv = arrayOf("aid" to "s1", "who" to "seimei", "action" to "secret", "target" to "ask you for a secret",
            "detail" to "Home Assistant token", "expires" to 1e10, "secret" to secret)))
        c.add(ev("approval", kv = arrayOf("aid" to "s2", "who" to "seimei", "action" to "desktop", "target" to "x", "detail" to "d", "expires" to 1e10)))
        val (s1, s2) = c.items.filterIsInstance<Item.Approval>()
        assertEquals(Secret("ha_token", "Home Assistant token", "for the plugin", false, true), s1.secret)
        assertNull(s2.secret)
        assertEquals(2, c.waiting)
    }

    @Test fun settledCardHasNoFollowUp() {
        val c = Chat(utc)
        val t = 1_800_000_000.0
        c.add(ev("approval", t, "aid" to "a1", "who" to "seimei", "action" to "desktop", "target" to "close firefox", "detail" to "d", "expires" to 1e10))
        c.add(ev("approval_done", t + 5, "aid" to "a1", "outcome" to "approved"))
        c.fold(ev("system", t + 8, "text" to "Closed firefox.", "lane" to "t"))
        assertTrue(c.items.none { it is Item.Fold })
        c.fold(ev("system", t + 8 + AFTER_CARD, "text" to "The desktop is back.", "lane" to "t"))
        assertEquals(1, c.items.filterIsInstance<Item.Fold>().size)
    }

    @Test fun repeatedNotesCountUp() {
        val c = Chat(utc)
        c.add(ev("system", 1_800_000_000.0, "text" to "The desktop is back."))
        c.add(ev("system", 1_800_000_100.0, "text" to "The desktop is back."))
        c.add(ev("system", 1_800_000_100.0 + REPEAT + 200, "text" to "The desktop is back."))
        val notes = c.items.filterIsInstance<Item.Note>()
        assertEquals(listOf(2, 1), notes.map { it.n })
    }

    @Test fun dayChips() {
        val c = Chat(utc)
        c.add(ev("user", 1_800_000_000.0, "text" to "a"))
        c.add(ev("user", 1_800_000_060.0, "text" to "b"))
        c.add(ev("user", 1_800_000_000.0 + 86_400, "text" to "c"))
        assertEquals(2, c.items.count { it is Item.Day })
        assertTrue(c.items[0] is Item.Day)
    }

    @Test fun workerEvents() {
        val c = Chat(utc)
        c.add(ev("worker", kv = arrayOf("event" to "summoned", "name" to "fox", "worker" to "w1", "text" to "task", "model" to "opus", "cwd" to "/home/me/x")))
        c.add(ev("worker", kv = arrayOf("event" to "stopped", "name" to "fox", "worker" to "w1")))
        assertEquals("Summoned", c.items.filterIsInstance<Item.Worker>().single().event.replaceFirstChar { it.uppercase() }.take(8))
        assertEquals("fox was stopped", c.items.filterIsInstance<Item.Note>().single().text)
        assertEquals("~/x", home("/home/me/x"))
    }

    @Test fun userImages() {
        val c = Chat(utc)
        c.add(ev("user", kv = arrayOf("text" to "", "images" to org.json.JSONArray(listOf("a.jpg", "b.png")))))
        assertEquals(listOf("a.jpg", "b.png"), (c.items.last() as Item.Msg).images)
    }

    @Test fun localAttachments() {
        val c = Chat(utc)
        val pic = JSONObject().put("path", "/home/me/a.jpg").put("name", "a.jpg").put("size", 2048).put("kind", "image")
        val denied = JSONObject().put("name", "key.pem").put("kind", "file").put("denied", true)
        c.add(ev("user", kv = arrayOf("text" to "", "attachments" to org.json.JSONArray().put(pic).put(denied))))
        assertEquals(listOf(LocalRef("/home/me/a.jpg", "a.jpg", 2048, "image"), LocalRef("", "key.pem", -1, "file")),
            (c.items.last() as Item.Msg).local)
    }

    @Test fun files() {
        val c = Chat(utc)
        val f = JSONObject().put("id", "ab12").put("name", "notes.txt").put("size", 2048).put("kind", "text")
        c.add(ev("user", kv = arrayOf("text" to "", "files" to org.json.JSONArray().put(f))))
        assertEquals(listOf(FileRef("ab12", "notes.txt", 2048, "text")), (c.items.last() as Item.Msg).files)
        // The event's own id must not stand in for the file's.
        c.add(ev("file", kv = arrayOf("file" to "cd34", "name" to "a.pdf", "size" to (3 shl 20), "kind" to "pdf", "caption" to "c")))
        assertEquals(Item.Sent((c.items.last() as Item.Sent).key, FileRef("cd34", "a.pdf", 3L shl 20, "pdf"), "c", 1_800_000_000.0), c.items.last())
        assertEquals(false, expired(1_800_000_000.0, now = 1_800_000_000.0 + 29 * 86400))
        assertEquals(true, expired(1_800_000_000.0, now = 1_800_000_000.0 + 31 * 86400))
        assertEquals("2 KB", sizeText(2048))
        assertEquals("3.0 MB", sizeText(3L shl 20))
    }

    @Test fun artifacts() {
        val c = Chat(utc)
        c.add(ev("artifact", kv = arrayOf(
            "artifact" to "0123456789abcdef0123456789abcdef",
            "title" to "Demo Graph",
            "kind" to "svg",
            "size" to 4096,
            "url" to "/api/artifacts/0123456789abcdef0123456789abcdef",
            "from" to "worker-1",
            "worker" to "w1",
        )))
        val item = c.items.last() as Item.Artifact
        assertEquals(
            ArtifactRef("0123456789abcdef0123456789abcdef", "Demo Graph", "svg", 4096L, "/api/artifacts/0123456789abcdef0123456789abcdef"),
            item.artifact,
        )
        assertEquals("worker-1", item.from)
        assertEquals("w1", item.worker)
        assertEquals("showed you an artifact", phrase("mcp__seimei__show_artifact", 1))
        assertEquals("showed you 2 artifacts", phrase("mcp__seimei__show_artifact", 2))
    }

    @Test fun sessionTimelineEvents() {
        // A session's transcript names events by uuid, and tool results carry no id at all.
        val c = Chat(utc)
        c.add(JSONObject().put("id", "u-1").put("type", "user").put("text", "go").put("t", 1_800_000_000.0))
        c.add(JSONObject().put("id", "u-2:0").put("type", "tool").put("name", "Read").put("tool_id", "r").put("summary", "a").put("t", 1_800_000_001.0))
        c.add(JSONObject().put("type", "tool_result").put("tool_id", "r").put("text", "x"))
        c.add(JSONObject().put("id", "u-3:0").put("type", "tool").put("name", "Bash").put("tool_id", "b").put("summary", "make").put("t", 1_800_000_002.0))
        val a = c.items.filterIsInstance<Item.Activity>().single()
        assertEquals("su-2:0", a.key)
        assertEquals("Read a file, running a command", activityLabel(a.calls, "b"))
        assertEquals("Read a file, running a command", activityLabel(a.calls))
        assertTrue(c.items.map { it.key }.toSet().size == c.items.size)
    }

    @Test fun agentRows() {
        val now = System.currentTimeMillis() / 1000.0
        val seen = JSONObject()
        val busy = JSONObject().put("pid", 7).put("name", "gardener").put("status", "busy").put("since", now).put("project", "plants")
            .put("doing", JSONObject().put("tool", "Bash").put("what", "make").put("since", now - 250))
        val r = fromSession(busy, seen)
        assertEquals("work", r.state)
        assertEquals("make 4m", r.line)
        val asking = JSONObject().put("pid", 8).put("name", "q").put("status", "waiting").put("question", true).put("ask", "Keep 4?")
        assertEquals("ask" to "Keep 4?", fromSession(asking, seen).let { it.state to it.line })
        // The server words the wait (sessions.rs waiting_text); without it the row says only where it waits.
        val prompt = JSONObject().put("pid", 9).put("name", "p").put("status", "waiting").put("waiting_text", "Waiting for your OK to run Bash")
        assertEquals("Waiting for your OK to run Bash", fromSession(prompt, seen).line)
        assertEquals("Waiting on the server", fromSession(JSONObject().put("pid", 11).put("status", "waiting"), seen).line)
        val idle = JSONObject().put("pid", 10).put("name", "i").put("status", "idle").put("line", "Done.").put("context", 41)
        assertEquals(41, fromSession(idle, seen).context)
        assertNull(fromSession(prompt, seen).context)
        val w = JSONObject().put("id", "w1").put("name", "dot").put("state", "running")
            .put("doing", JSONObject().put("name", "Edit").put("summary", "router.cpp"))
        assertEquals("Editing a file: router.cpp", fromWorker(w).line)

        // Raw untitled harness fallback names become readable and do not light up as fresh when idle and empty.
        val rawIdle = JSONObject().put("pid", 99).put("name", "vibe ea16d9e9").put("kind", "vibe")
            .put("status", "idle").put("since", now).put("active", now).put("session_id", "ea16d9e9")
        val formatted = fromSession(rawIdle, seen)
        assertEquals("Untitled Vibe", formatted.name)
        assertEquals("Idle in terminal", formatted.line)
        assertEquals(false, formatted.fresh)
        assertEquals(true, formatted.untitled)

        val rawProj = JSONObject().put("pid", 100).put("name", "vibe 7e4d594f").put("kind", "vibe")
            .put("project", "orchard").put("status", "idle").put("since", now).put("active", now).put("line", "Ready")
        val withProj = fromSession(rawProj, seen)
        assertEquals("orchard (Vibe)", withProj.name)
        assertEquals(false, withProj.untitled)
    }

    @Test fun peerMessageStripsPrefixAndCarriesSender() {
        val c = Chat(utc)
        c.add(ev("user", kv = arrayOf(
            "text" to "[from peer gate (w2), hop 1/6]\nCheck the schema.",
            "from_worker" to "w2",
            "from_name" to "gate",
            "peer_hop" to 1,
            "peer_cap" to 6,
        )))
        val hop = c.items.filterIsInstance<Item.Hop>().single()
        assertEquals("gate", hop.from)
        assertEquals("peer", hop.to)
        assertEquals(false, hop.isChannel)
        assertEquals(1, hop.hop)
        assertEquals(6, hop.cap)
        assertEquals("Check the schema.", hop.text)
        assertEquals("messaged a peer", phrase("mcp__shikigami__message_peer", 1))
        assertEquals("sent 2 peer messages", phrase("mcp__shikigami__message_peer", 2))
        assertEquals("messaging a peer", doingPhrase("mcp__shikigami__message_peer"))
    }

    @Test fun projectTintsMatchTheWebPage() {
        // The page's tint(): h = (h * 31 + code) >>> 0, then TINTS[h % 10]; weather -> 2, plants -> 8, seimei -> 6.
        assertEquals(Color(0xFF94E2D5), tintOf("weather", MOCHA))
        assertEquals(Color(0xFFEBA0AC), tintOf("plants", MOCHA))
        assertEquals(Color(0xFFF9E2AF), tintOf("seimei", MOCHA))
    }

    /** Routes like the view model: trajectory events whole into one Chat, a fold line into the other. */
    private fun lanes(vararg evs: JSONObject): Pair<Chat, Chat> {
        val asks = Asks()
        val chat = Chat(utc, asks = asks)
        val trail = Chat(utc, "t", asks)
        for (e in evs) if (e.inTraj()) { trail.add(e); chat.fold(e) } else chat.add(e)
        return chat to trail
    }

    @Test fun trajectoryFoldsIntoOneLine() {
        val (chat, trail) = lanes(
            ev("user", kv = arrayOf("text" to "go")),
            ev("worker", kv = arrayOf("event" to "done", "worker" to "w1", "name" to "app-tester", "text" to "ok", "lane" to "t")),
            ev("system", kv = arrayOf("text" to "Session is back.", "lane" to "t")),
            ev("worker", kv = arrayOf("event" to "failed", "worker" to "w2", "name" to "asr-bench", "text" to "no", "lane" to "t")),
            ev("assistant", kv = arrayOf("text" to "noted", "lane" to "t", "turn" to 5, "why" to "app-tester finished")),
        )
        val f = chat.items.filterIsInstance<Item.Fold>().single()
        assertEquals("app-tester finished, asr-bench failed, and 1 more", f.text)
        assertTrue(chat.items.none { it is Item.Worker })
        assertEquals(2, trail.items.filterIsInstance<Item.Worker>().size)
        assertEquals("after app-tester finished", trail.items.filterIsInstance<Item.Trig>().single().text)
        assertEquals(5L, trail.items.filterIsInstance<Item.Msg>().single().reply)
        assertEquals("noted", trail.said[5L])
    }

    @Test fun aRunWithNothingToNameLeavesNoLine() {
        // seimei on its own, over the user's sessions: tools and a trajectory: reply, nothing for the user.
        val quiet = arrayOf(
            ev("tool", kv = arrayOf("name" to "session_peek", "tool_id" to "a", "lane" to "t", "turn" to 9, "why" to "notes waited 30 min")),
            ev("tool_result", kv = arrayOf("tool_id" to "a", "text" to "idle", "lane" to "t", "turn" to 9)),
            ev("assistant", kv = arrayOf("text" to "nothing for the user", "lane" to "t", "turn" to 9, "why" to "notes waited 30 min")),
        )
        val (chat, trail) = lanes(ev("user", kv = arrayOf("text" to "go")), *quiet)
        assertTrue(chat.items.none { it is Item.Fold })
        assertEquals("the trajectory keeps it", 1, trail.items.filterIsInstance<Item.Msg>().size)
        // A report later in the same stretch still gets its line.
        val (named, _) = lanes(*quiet, ev("worker", kv = arrayOf("event" to "done", "worker" to "w1", "name" to "dev", "text" to "ok", "lane" to "t")))
        assertEquals("dev finished", named.items.filterIsInstance<Item.Fold>().single().text)
    }

    @Test fun anchorOnlyWhenSomethingSitsBetween() {
        val (chat, _) = lanes(
            ev("user", kv = arrayOf("text" to "first question")),
            ev("assistant", kv = arrayOf("text" to "right below", "lane" to "c", "re" to 1)),
            ev("worker", kv = arrayOf("event" to "asking", "worker" to "w1", "name" to "x", "text" to "which?")),
            ev("assistant", kv = arrayOf("text" to "after a card", "lane" to "c", "re" to 1)),
        )
        val msgs = chat.items.filterIsInstance<Item.Msg>()
        assertNull(msgs[1].anchor)
        assertEquals(Anchor("first question", "e1", "c"), msgs[2].anchor)
    }

    @Test fun reportInTrajectorySettlesAskInChat() {
        val (chat, _) = lanes(
            ev("worker", kv = arrayOf("event" to "asking", "worker" to "w1", "name" to "x", "text" to "which?")),
            ev("worker", kv = arrayOf("event" to "done", "worker" to "w1", "name" to "x", "text" to "ok", "lane" to "t")),
        )
        assertEquals("Answered", chat.items.filterIsInstance<Item.Worker>().single().settled)
    }

    @Test fun aSettledAskFoldsWithNoNote() {
        // seimei's message answers one; the user marks the other done.
        val (chat, _) = lanes(
            ev("worker", kv = arrayOf("event" to "asking", "worker" to "w1", "name" to "x", "text" to "which?")),
            ev("worker", kv = arrayOf("event" to "settled", "worker" to "w1", "name" to "x", "by" to "seimei")),
            ev("worker", kv = arrayOf("event" to "asking", "worker" to "w2", "name" to "y", "text" to "still?")),
            ev("worker", kv = arrayOf("event" to "settled", "worker" to "w2", "name" to "y", "by" to "user")),
        )
        assertEquals(listOf("Answered", "Done"), chat.items.filterIsInstance<Item.Worker>().map { it.settled })
        assertTrue(chat.items.none { it is Item.Note })
    }

    @Test fun quotedReplyShowsItsAnchor() {
        val (chat, _) = lanes(ev("user", kv = arrayOf("text" to "ship it", "quote" to "app-tester is done", "quote_id" to 9)))
        assertEquals(Anchor("app-tester is done", "e9", "t"), chat.items.filterIsInstance<Item.Msg>().single().anchor)
    }

    @Test fun archivedSearchShowsTheMatch() {
        val w = JSONObject().put("id", "a1").put("name", "prefill-sweep").put("state", "done").put("archived", true)
            .put("task", "Sweep the prefill tiles and report the best").put("summary", "Report: pp2048 1612 ms at matched clock; GPU held 41 min")
        val a = fromWorker(w)
        assertTrue(a.archived)
        val (line, at) = searchLine(a, "gpu")
        assertTrue(line.startsWith("…") && !line.startsWith("…12"))
        assertEquals("gpu", line.substring(at, at + 3).lowercase())
        assertEquals("Sweep the prefill tiles and report the best" to 10, searchLine(a, "prefill"))
        assertEquals(a.line to -1, searchLine(a, ""))
    }

    @Test fun repliesQuoteMessagesAndCards() {
        val c = Chat(utc)
        c.add(ev("user", kv = arrayOf("text" to "go")))
        c.add(ev("assistant", kv = arrayOf("text" to "On it.")))
        c.add(ev("worker", kv = arrayOf("event" to "asking", "name" to "npu-dma", "worker" to "ab12", "text" to "\nWhich branch?\nmore")))
        c.add(ev("worker", kv = arrayOf("event" to "summoned", "name" to "x", "worker" to "cd34", "text" to "task")))
        c.add(ev("approval", kv = arrayOf("aid" to "a1", "who" to "seimei", "action" to "command", "target" to "delete a session",
            "detail" to "x", "expires" to 0.0)))
        val quotes = c.items.mapNotNull { it.quote("c") }
        assertEquals(listOf("On it.", "npu-dma asks: Which branch?", "seimei wants to delete a session"), quotes.map { it.text })
        assertEquals(listOf(2L, 3L, 5L), quotes.map { it.id })
        assertNull(c.items.filterIsInstance<Item.Msg>().first { it.role == "user" }.quote("c"))
    }

    @Test fun userAnchorGoesToTheQuotedLane() {
        val c = Chat(utc)
        c.add(ev("user", kv = arrayOf("text" to "yes", "quote" to "npu-dma finished: done", "quote_id" to 7, "quote_lane" to "c")))
        c.add(ev("user", kv = arrayOf("text" to "old", "quote" to "earlier", "quote_id" to 3)))
        val a = c.items.filterIsInstance<Item.Msg>().map { it.anchor!! }
        assertEquals(listOf("c", "t"), a.map { it.lane })
        assertEquals("e7", a[0].goto)
    }

    @Test fun dayKeysStayUniqueOnBackwardClockJump() {
        val c = Chat(utc)
        val day2 = 1_800_000_000.0 + 86_400
        val day1 = 1_800_000_000.0
        c.add(ev("user", day2, "text" to "before reboot"))
        c.add(ev("user", day1, "text" to "pre-ntp clock"))
        c.add(ev("user", day2 + 60, "text" to "after ntp sync"))
        val days = c.items.filterIsInstance<Item.Day>()
        assertEquals(3, days.size)
        assertEquals(3, days.map { it.key }.toSet().size)
    }

    @Test fun liveInsertIndexHoistsAboveNewerUserAndPending() {
        val c = Chat(utc)
        val u1 = ev("user", kv = arrayOf("text" to "first"))
        val u1Id = u1.getLong("id")
        c.add(u1)
        assertEquals(-1, c.liveInsertIndex(u1Id, hasPending = false))
        assertEquals(0, c.liveInsertIndex(u1Id, hasPending = true))

        val u2 = ev("user", kv = arrayOf("text" to "second"))
        val u2Id = u2.getLong("id")
        c.add(u2)
        // Reversed list has [User 2, User 1, Day]; split=1 puts live above User 2 and below User 1.
        assertEquals(1, c.liveInsertIndex(u1Id, hasPending = false))

        // Once User 2 has an answer, late deltas for User 1 no longer hoist past User 2.
        c.add(ev("assistant", kv = arrayOf("text" to "reply 2", "re" to u2Id)))
        assertEquals(-1, c.liveInsertIndex(u1Id, hasPending = false))
    }

    @Test fun missedSinceCountsHoistedRepliesAndIgnoresOlderPrepends() {
        val c = Chat(utc)
        val u1 = ev("user", kv = arrayOf("text" to "first"))
        val u1Id = u1.getLong("id")
        c.add(u1)
        val u2 = ev("user", kv = arrayOf("text" to "second"))
        c.add(u2)
        val leftMax = maxEventId(c.items.asReversed())
        assertEquals(u2.getLong("id"), leftMax)

        // A late reply to u1 hoists above u2, so rows[0] stays u2, yet missedSince still counts it.
        c.add(ev("assistant", kv = arrayOf("text" to "late reply 1", "re" to u1Id)))
        assertEquals(1, missedSince(c.items.asReversed(), leftMax))

        // Older history prepended with smaller ids must not inflate missed count.
        val withOlder = listOf(Item.Msg("e0", "user", "old", emptyList(), 0.0)) + c.items
        assertEquals(1, missedSince(withOlder.asReversed(), leftMax))
    }

    @Test fun headerNamesActiveHarness() {
        assertEquals("on codex", harnessLabel("acp:codex"))
        assertEquals("on agy", harnessLabel("acp:agy"))
        assertEquals("on claude", harnessLabel("claude"))
        assertEquals("on vibe", harnessLabel("vibe"))
        assertNull(harnessLabel(""))
    }

    @Test fun lateReplyHoistsBeforeNextUserMessageWithoutBogusQuote() {
        val c = Chat(utc)
        c.add(ev("user", kv = arrayOf("text" to "turn N question")))
        val u1 = id
        c.add(ev("tool", kv = arrayOf("name" to "Bash", "tool_id" to "t1", "summary" to "ls")))
        c.add(ev("user", kv = arrayOf("text" to "how much sniping did it take")))
        val u2 = id
        c.add(ev("assistant", kv = arrayOf("text" to "turn N answer", "lane" to "c", "re" to u1)))
        val a1 = id
        c.add(ev("tool_result", kv = arrayOf("tool_id" to "t1", "text" to "ok", "error" to false)))
        c.add(ev("tool", kv = arrayOf("name" to "Bash", "tool_id" to "t2", "summary" to "pwd")))
        c.add(ev("offer", kv = arrayOf("re" to a1, "lane" to "c")))

        val rows = c.items.filter { it !is Item.Day }
        assertEquals(5, rows.size)
        assertEquals("turn N question", (rows[0] as Item.Msg).text)
        val act1 = rows[1] as Item.Activity
        assertEquals(false, act1.calls[0].running)
        val reply = rows[2] as Item.Msg
        assertEquals("turn N answer", reply.text)
        assertNull(reply.anchor)
        assertEquals(true, reply.offer)
        assertEquals("how much sniping did it take", (rows[3] as Item.Msg).text)
        assertEquals("t2", (rows[4] as Item.Activity).calls[0].id)

        // Explicit re_pin stays at the tail with its quote chip.
        c.add(ev("assistant", kv = arrayOf("text" to "turn N+1 answer", "lane" to "c", "re" to u2)))
        c.add(ev("assistant", kv = arrayOf("text" to "late unpinned after answered", "lane" to "c", "re" to u1)))
        c.add(ev("assistant", kv = arrayOf("text" to "pinned back", "lane" to "c", "re" to u1, "re_pin" to true)))
        val tail = c.items.filterIsInstance<Item.Msg>().takeLast(3)
        assertEquals(listOf("turn N+1 answer", "late unpinned after answered", "pinned back"), tail.map { it.text })
        assertEquals("e$u1", tail[2].anchor?.goto)
    }

    @Test fun peerAndChannelHopsRenderAndFold() {
        val c = Chat(utc)
        val t = Chat(utc, lane = "t")
        val peer = ev("peer_message", kv = arrayOf(
            "lane" to "t", "from_worker" to "wa", "from_name" to "builder",
            "to_worker" to "wb", "to_name" to "gate", "hop" to 1, "cap" to 6, "rotated" to true,
            "channel" to "swarm-a", "text" to "ready for review",
        ))
        val chan = ev("channel_message", kv = arrayOf(
            "lane" to "t", "channel" to "swarm-a", "from_worker" to "wa", "from_name" to "builder",
            "recipients" to org.json.JSONArray(listOf("gate", "scout")), "hop" to 2, "cap" to 20,
            "text" to "status update",
        ))
        t.add(peer)
        c.fold(peer)
        t.add(chan)
        c.fold(chan)
        val hops = t.items.filterIsInstance<Item.Hop>()
        assertEquals(2, hops.size)
        assertEquals("builder", hops[0].from)
        assertEquals("gate", hops[0].to)
        assertEquals(false, hops[0].isChannel)
        assertEquals(true, hops[0].rotated)
        assertEquals("swarm-a", hops[0].channel)
        assertEquals("builder", hops[1].from)
        assertEquals("#swarm-a", hops[1].to)
        assertEquals(true, hops[1].isChannel)
        assertEquals(listOf("gate", "scout"), hops[1].recipients)
        val fold = c.items.filterIsInstance<Item.Fold>().single()
        assertTrue(fold.text, fold.text.contains("builder → gate"))

        // Worker-local incoming peer/channel user event strips header and renders as Hop.
        val w = Chat(utc)
        w.add(ev("user", kv = arrayOf(
            "from_worker" to "wa", "from_name" to "builder", "channel" to "swarm-a",
            "peer_hop" to 1, "peer_cap" to 20,
            "text" to "[from #swarm-a - builder (wa), msg 1/20]\nhello team",
        )))
        val whop = w.items.filterIsInstance<Item.Hop>().single()
        assertEquals("#swarm-a", whop.to)
        assertEquals("hello team", whop.text)
    }

    @Test fun compactChatDropsFoldTrigAndMergesQuietRun() {
        val c = Chat(utc)
        c.add(ev("user", kv = arrayOf("text" to "check build")))
        c.add(ev("tool", kv = arrayOf("name" to "Bash", "tool_id" to "t1", "summary" to "cargo test")))
        c.add(ev("reasoning", kv = arrayOf("text" to "Running checks")))
        c.add(ev("worker", kv = arrayOf("event" to "summoned", "worker" to "w1", "name" to "qa", "text" to "test", "model" to "opus", "cwd" to "/tmp")))
        c.add(ev("worker", kv = arrayOf("event" to "done", "worker" to "w1", "name" to "qa", "text" to "ok", "model" to "opus", "cwd" to "/tmp")))
        c.fold(ev("worker", kv = arrayOf("event" to "done", "worker" to "w2", "name" to "other", "text" to "ok", "lane" to "t")))
        c.add(ev("assistant", kv = arrayOf("text" to "All green.")))

        val compact = compactChatItems(c.items).filter { it !is Item.Day }
        assertEquals(3, compact.size)
        assertTrue(compact.none { it is Item.Fold || it is Item.Trig })
        val quiet = compact[1] as Item.Activity
        assertEquals(4, quiet.steps.size)
        assertEquals("Running a command, 2 agent updates", activityStepsLabel(quiet.steps))
        assertEquals("All green.", (compact[2] as Item.Msg).text)
    }

}

class MarkdownTest {
    private val md = Markdown(MdColors(Color.Magenta, Color.Gray))

    @Test fun blocks() {
        val b = md.parse("# Title\n\npara **bold** and `code`\nnext line\n\n- one\n- two\n  - nested\n\n1. a\n2. b\n\n```\nx < y\n```\n\n> quote\n\n---\n\n| a | b |\n|---|---|\n| 1 | 2 |")
        assertEquals(listOf("Heading", "Para", "Bullets", "Bullets", "Code", "Quote", "Rule", "Table"), b.map { it::class.simpleName })
        val p = b[1] as Block.Para
        assertEquals("para bold and code\nnext line", p.text.text)
        val ul = b[2] as Block.Bullets
        assertEquals(2, ul.items.size)
        assertEquals(2, ul.items[1].size)
        assertTrue(ul.items[1][1] is Block.Bullets)
        val ol = b[3] as Block.Bullets
        assertTrue(ol.ordered)
        assertEquals("x < y", (b[4] as Block.Code).text)
        val t = b[7] as Block.Table
        assertEquals(listOf("a", "b"), t.head.map { it.text })
        assertEquals(listOf("1", "2"), t.rows[0].map { it.text })
    }

    @Test fun streamMatchesWholeParse() {
        // Every prefix, as a reply streams in char by char: lists over blank lines, a table under a paragraph, an open fence, CRLF.
        val doc = "# Plan\r\n\nintro **bold** and \$a_1 + b_2\$ and a | pipe\n|---|---|\n| 1 | 2 |\n\n" +
            "\$\$\n\\sum_{i=1}^{n} \\frac{x_i}{2}\n\$\$\n\n\$\$x^2 + 1\$\$\n\n- one\n\n  more of one\n- two\n  1. sub\n\n" +
            "after the list\n> quote\n> on\n\n```kotlin\nval x = 1\n\nval y = 2\n```\n---\nsee [docs](https://x.org/a) *end*\n\n- a\n\n- b\n\ntext\na | b\n|-x is no table\n"
        val stream = MdStream(md)
        for (n in 0..doc.length) assertEquals("prefix $n", md.parse(doc.take(n)), stream.parse(doc.take(n)))
        // A new text that does not extend the old one starts over.
        assertEquals(md.parse("other\n\n- x"), stream.parse("other\n\n- x"))
    }

    @Test fun inlineLinks() {
        val s = md.inline("see [the docs](https://x.org/a) or https://y.org/b. and snake_case_name, 2*3*4")
        assertEquals("see the docs or https://y.org/b. and snake_case_name, 2*3*4", s.text)
        val links = s.getLinkAnnotations(0, s.length).map { (it.item as androidx.compose.ui.text.LinkAnnotation.Url).url }
        assertEquals(listOf("https://x.org/a", "https://y.org/b"), links)
    }

    @Test fun italicAndStrike() {
        val s = md.inline("*it* _also_ ~~gone~~ **b** *i*")
        assertEquals("it also gone b i", s.text)
        assertTrue(s.spanStyles.size >= 5)
    }

    @Test fun mathBlocksAndInline() {
        val b = md.parse("Euler \$e^{i\\pi} + 1 = 0\$ and \\(\\alpha_1 + \\beta_2\\)\n\n\$\$\n\\sum_{i=1}^{n} \\frac{x_i}{2}\n\$\$\n\n\\[\n\\alpha \\to \\beta\n\\]")
        assertEquals(listOf("Para", "Math", "Math"), b.map { it::class.simpleName })
        val p = b[0] as Block.Para
        assertTrue(p.text.text, p.text.text.contains("e^iπ + 1 = 0"))
        assertTrue(p.text.text, p.text.text.contains("α_1 + β_2"))
        assertTrue(formatMath((b[1] as Block.Math).tex).contains("∑"))
        assertTrue(formatMath((b[1] as Block.Math).tex).contains("(x_i)/(2)"))
        assertEquals("α → β", formatMath((b[2] as Block.Math).tex))
        // Currency and code spans stay untouched.
        assertEquals("costs \$5 and \$10, or \$5-\$10, and \$x^2\$", md.inline("costs \$5 and \$10, or \$5-\$10, and `\$x^2\$`").text)
    }

    @Test fun fileLinksAndLocalImages() {
        val s = md.inline("see [math.js](file:///srv/my%20dir/math.js#L10-L20) and [plain](file:///tmp/a.txt)")
        assertEquals("see math.js:10-20 and plain", s.text)
        val links = s.getLinkAnnotations(0, s.length).map { (it.item as androidx.compose.ui.text.LinkAnnotation.Url).url }
        assertEquals(listOf("file:///srv/my%20dir/math.js#L10-L20", "file:///tmp/a.txt"), links)
        val parsed = parseFileUri("file:///srv/my%20dir/math.js#L10-L20")
        assertEquals(FileTarget("/srv/my dir/math.js", 10, 20), parsed)

        val blocks = md.parse("before\n\n![shot](file:///tmp/shot.png)\n\nafter")
        assertEquals(listOf("Para", "LocalImage", "Para"), blocks.map { it::class.simpleName })
        assertEquals(Block.LocalImage("/tmp/shot.png", "shot"), blocks[1])
    }

    @Test fun pluginToolsPhraseLikeBefore() {
        // #61: the built-in plugins' tools have their own servers; old events keep the old names.
        assertEquals(phrase("mcp__seimei__browser_tabs", 1), phrase("mcp__browser__browser_tabs", 1))
        assertEquals("took a screenshot", phrase("mcp__desktop__screenshot", 1))
        assertEquals("used watch add", phrase("mcp__watch__watch_add", 1))
        assertEquals("used x tool", phrase("mcp__mytool__x_tool", 1))
        assertEquals("checked the shikigami", phrase("mcp__seimei__workers", 1))
        assertEquals("archived a shikigami", phrase("mcp__seimei__archive", 1))
        assertEquals("archived 2 shikigami", phrase("mcp__seimei__archive", 2))
        assertEquals("asked you a question", phrase("mcp__seimei__ask", 1))
    }

    @Test fun harnessModelsAndEffortsFallbackAndOverride() {
        val empty = parseHarnesses(null)
        assertEquals(MODELS, harnessModels(JSONObject(), empty.map))
        assertEquals(EFFORTS, harnessEfforts(JSONObject(), empty.map))

        val hello = JSONObject(
            """{"seimei":1,"name":"seimei","harnesses":{"default":"acp:agy","thread":"acp:plain","list":{"builtin":{"models":["opus","sonnet","haiku"],"default_model":"opus","effort":true,"efforts":["low","medium","high","xhigh","max"]},"acp:agy":{"models":["gemini-pro","gemini-flash"],"default_model":"gemini-pro","effort":false,"efforts":[]},"acp:plain":{"models":[],"default_model":"","effort":false,"efforts":[]}}}}"""
        )
        val parsed = parseHarnesses(hello)
        assertEquals("agy", parsed.default)
        assertEquals("plain", parsed.thread)
        assertEquals(listOf("gemini-pro", "gemini-flash"), harnessModels(JSONObject().put("harness", "acp:agy"), parsed.map, parsed.default))
        assertEquals(listOf("gemini-pro", "gemini-flash"), harnessModels(JSONObject().put("harness", "agy"), parsed.map, parsed.default))
        assertEquals(emptyList<String>(), harnessEfforts(JSONObject().put("harness", "acp:agy"), parsed.map, parsed.default))
        assertEquals(listOf("opus", "sonnet", "haiku"), harnessModels(JSONObject().put("model", "opus"), parsed.map, parsed.default))
        assertEquals(EFFORTS, harnessEfforts(JSONObject().put("model", "opus"), parsed.map, parsed.default))
        assertEquals(emptyList<String>(), harnessModels(JSONObject().put("harness", "acp:plain"), parsed.map, parsed.default))
        assertEquals(emptyList<String>(), harnessEfforts(JSONObject().put("harness", "acp:plain"), parsed.map, parsed.default))
        assertEquals(emptyList<String>(), harnessModels(JSONObject(), parsed.map, parsed.thread))
    }

    @Test fun animatedGifDetectionAndExtHelper() {
        val header = byteArrayOf(
            'G'.code.toByte(), 'I'.code.toByte(), 'F'.code.toByte(), '8'.code.toByte(), '9'.code.toByte(), 'a'.code.toByte(),
            1, 0, 1, 0, 0x00, 0, 0, // 1x1, no GCT
        )
        val gce = byteArrayOf(0x21, 0xF9.toByte(), 0x04, 0x00, 0x0A, 0x00, 0x00, 0x00)
        val frame = byteArrayOf(0x2C, 0, 0, 0, 0, 1, 0, 1, 0, 0x00, 0x02, 0x02, 0x4C, 0x01, 0x00)
        val trailer = byteArrayOf(0x3B)

        val single = header + gce + frame + trailer
        val animated = header + gce + frame + gce + frame + trailer

        assertTrue(Seimei.isGifBytes(single))
        assertTrue(Seimei.isGifBytes(animated))
        assertTrue(!Seimei.isAnimatedGif(byteArrayOf(0x89.toByte(), 'P'.code.toByte(), 'N'.code.toByte(), 'G'.code.toByte())))
        assertTrue(!Seimei.isAnimatedGif(byteArrayOf()))

        assertEquals("file.gif", Seimei.nameWithExt("file", "image/gif"))
        assertEquals("clip.gif", Seimei.nameWithExt("clip.gif", "image/gif"))
        assertEquals("sticker.webp", Seimei.nameWithExt("sticker", "image/webp"))
    }
}
