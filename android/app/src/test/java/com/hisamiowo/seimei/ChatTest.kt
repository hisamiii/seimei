package com.hisamiowo.seimei

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import java.time.ZoneId
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test

class ChatTest {
    private val utc = ZoneId.of("UTC")
    private var id = 0L

    private fun ev(type: String, vararg kv: Pair<String, Any>, t: Double = 1_800_000_000.0) =
        obj("id" to ++id, "type" to type, "t" to t, *kv)

    private fun user(text: String, t: Double = 1_800_000_000.0) = ev("user", "text" to text, t = t)

    private fun event(type: String, fields: JSONObject, t: Double = 1_800_000_000.0) =
        fields.put("id", ++id).put("type", type).put("t", t)

    private fun tool(
        name: String,
        id: String,
        summary: String? = null,
        command: String? = null,
        lane: String? = null,
        turn: Int? = null,
        why: String? = null,
    ) =
        ev("tool", "name" to name, "tool_id" to id).apply {
            if (summary != null) put("summary", summary)
            if (command != null) put("command", command)
            if (lane != null) put("lane", lane)
            if (turn != null) put("turn", turn)
            if (why != null) put("why", why)
        }

    private fun toolResult(id: String, text: String, error: Boolean = false) =
        ev("tool_result", "tool_id" to id, "text" to text, "error" to error)

    private fun worker(
        event: String,
        worker: String,
        name: String,
        text: String? = null,
        lane: String? = null,
        model: String? = null,
        cwd: String? = null,
        by: String? = null,
    ) =
        ev("worker", "event" to event, "worker" to worker, "name" to name).apply {
            if (text != null) put("text", text)
            if (lane != null) put("lane", lane)
            if (model != null) put("model", model)
            if (cwd != null) put("cwd", cwd)
            if (by != null) put("by", by)
        }

    private fun approval(
        aid: String,
        action: String,
        target: String,
        detail: String = "d",
        expires: Double = 1e10,
        secret: JSONObject? = null,
        t: Double = 1_800_000_000.0,
    ) =
        ev(
                "approval",
                "aid" to aid,
                "who" to "seimei",
                "action" to action,
                "target" to target,
                "detail" to detail,
                "expires" to expires,
                t = t,
            )
            .apply { if (secret != null) put("secret", secret) }

    private fun assistant(
        text: String,
        lane: String? = null,
        re: Long? = null,
        turn: Int? = null,
        why: String? = null,
        rePin: Boolean? = null,
        t: Double = 1_800_000_000.0,
    ) =
        ev("assistant", "text" to text, t = t).apply {
            if (lane != null) put("lane", lane)
            if (re != null) put("re", re)
            if (turn != null) put("turn", turn)
            if (why != null) put("why", why)
            if (rePin != null) put("re_pin", rePin)
        }

    private fun system(text: String, lane: String? = null, t: Double = 1_800_000_000.0) =
        ev("system", "text" to text, t = t).apply { if (lane != null) put("lane", lane) }

    private fun quotedUser(text: String, quote: String, quoteId: Int, quoteLane: String? = null) =
        ev("user", "text" to text, "quote" to quote, "quote_id" to quoteId).apply {
            if (quoteLane != null) put("quote_lane", quoteLane)
        }

    private fun peerUser(
        text: String,
        fromWorker: String,
        fromName: String,
        hop: Int,
        cap: Int,
        channel: String? = null,
    ) =
        ev(
                "user",
                "text" to text,
                "from_worker" to fromWorker,
                "from_name" to fromName,
                "peer_hop" to hop,
                "peer_cap" to cap,
            )
            .apply { if (channel != null) put("channel", channel) }

    @Test
    fun toolsGroupIntoOneActivity() {
        val c = Chat(utc)
        c.addAll(
            tool("Bash", "a", "ls"),
            tool("Bash", "b", "pwd"),
            tool("Read", "c", "x"),
            toolResult("a", "out"),
        )
        val a = c.items.filterIsInstance<Item.Activity>().single()
        assertEquals(3, a.calls.size)
        assertFalse(a.calls[0].running)
        assertEquals("out", a.calls[0].out)
        assertEquals("Ran 2 commands, reading a file", activityLabel(a.calls))
        c.addAll(assistant("hi"), tool("Bash", "d", "x"))
        assertEquals(2, c.items.filterIsInstance<Item.Activity>().size)
    }

    @Test
    fun updatesAndReasoningFoldInsideActivity() {
        val c = Chat(utc)
        c.addAll(
            ev("update", "text" to "Checking which frames are there."),
            tool("Bash", "a", "ls frames", command = "ls frames\nwc -l"),
            toolResult("a", ""),
            tool("Bash", "b", "ls old"),
            ev("update", "text" to "Both are there."),
            tool("Bash", "c", "mv a b"),
            ev("reasoning", "text" to "Rename done, say so."),
            assistant("Renamed."),
            ev("reasoning", "text" to "Only thinking here."),
        )
        val rows = c.items.filter { it !is Item.Day }
        assertEquals(3, rows.size)
        val first = rows[0] as Item.Activity
        assertEquals(
            listOf("Thought", "Tool", "Tool", "Thought", "Tool", "Thought"),
            first.steps.map { it::class.simpleName },
        )
        assertEquals("ls frames\nwc -l", first.calls[0].command)
        assertEquals("", first.calls[0].out)
        assertEquals("Ran 2 commands, running a command", activityLabel(first.calls))
        assertEquals("Renamed.", (rows[1] as Item.Msg).text)
        assertTrue((rows[2] as Item.Activity).calls.isEmpty())
        assertEquals("Thought", activityLabel((rows[2] as Item.Activity).calls))
    }

    @Test
    fun threadTagsSenderAndOffer() {
        val c = Chat(utc)
        c.addAll(
            ev("user", "text" to "reuse the sheet", "thread" to "t1", "thread_name" to "kryosheet"),
            assistant("ok"),
        )
        val re = id
        c.addAll(
            ev("offer", "re" to re, "lane" to "c"),
            ev("user", "text" to "check the mount", "from" to "seimei"),
        )
        val msgs = c.items.filterIsInstance<Item.Msg>()
        assertEquals("t1" to "kryosheet", msgs[0].thread to msgs[0].threadName)
        assertEquals(listOf(false, true, false), msgs.map { it.offer })
        assertEquals("seimei", msgs[2].sender)
        assertTrue(c.items.none { it is Item.Trig })
    }

    @Test
    fun summonToolIsSkipped() {
        val c = Chat(utc)
        c.addAll(tool("mcp__seimei__summon", "s", "x"), tool("mcp__seimei__ask", "q", "x"))
        assertTrue(c.items.none { it is Item.Activity })
    }

    @Test
    fun outcomeBeforeCardStillSettles() {
        val c = Chat(utc)
        c.add(obj("id" to ++id, "type" to "approval_done", "aid" to "q1", "outcome" to "denied"))
        c.add(approval("q1", "desktop", "x"))
        assertEquals("denied", c.items.filterIsInstance<Item.Approval>().single().outcome)
        assertEquals(0, c.waiting)
        c.add(approval("q2", "edit", "x"))
        assertEquals(1, c.waiting)
        assertNull(c.items.filterIsInstance<Item.Approval>().last().outcome)
        c.add(obj("id" to ++id, "type" to "approval_done", "aid" to "q2", "outcome" to "approved"))
        assertEquals("approved", c.items.filterIsInstance<Item.Approval>().last().outcome)
        assertEquals(0, c.waiting)
    }

    @Test
    fun secretCardCarriesWhatItAsksFor() {
        val c = Chat(utc)
        val secret =
            """{"name":"ha_token","label":"Home Assistant token","reason":"for the plugin","multiline":false,"replaces":true}"""
        c.addAll(
            approval(
                "s1",
                "secret",
                "ask you for a secret",
                detail = "Home Assistant token",
                secret = JSONObject(secret),
            ),
            approval("s2", "desktop", "x"),
        )
        val (s1, s2) = c.items.filterIsInstance<Item.Approval>()
        assertEquals(
            Secret("ha_token", "Home Assistant token", "for the plugin", false, true),
            s1.secret,
        )
        assertNull(s2.secret)
        assertEquals(2, c.waiting)
    }

    @Test
    fun settledCardHasNoFollowUp() {
        val c = Chat(utc)
        val t = 1_800_000_000.0
        c.add(approval("a1", "desktop", "close firefox", t = t))
        c.add(ev("approval_done", "aid" to "a1", "outcome" to "approved", t = t + 5))
        c.fold(system("Closed firefox.", lane = "t", t = t + 8))
        assertTrue(c.items.none { it is Item.Fold })
        c.fold(system("The desktop is back.", lane = "t", t = t + 8 + AFTER_CARD))
        assertEquals(1, c.items.filterIsInstance<Item.Fold>().size)
    }

    @Test
    fun repeatedNotesCountUp() {
        val c = Chat(utc)
        c.addAll(
            system("The desktop is back.", t = 1_800_000_000.0),
            system("The desktop is back.", t = 1_800_000_100.0),
            system("The desktop is back.", t = 1_800_000_100.0 + REPEAT + 200),
        )
        assertEquals(listOf(2, 1), c.items.filterIsInstance<Item.Note>().map { it.n })
    }

    @Test
    fun dayChips() {
        val c = Chat(utc)
        c.addAll(
            user("a", t = 1_800_000_000.0),
            user("b", t = 1_800_000_060.0),
            user("c", t = 1_800_000_000.0 + 86_400),
        )
        assertEquals(2, c.items.count { it is Item.Day })
        assertTrue(c.items[0] is Item.Day)
    }

    @Test
    fun workerEvents() {
        val c = Chat(utc)
        c.addAll(
            worker("summoned", "w1", "fox", "task", model = "opus", cwd = "/home/me/x"),
            worker("stopped", "w1", "fox"),
        )
        assertEquals(
            "Summoned",
            c.items
                .filterIsInstance<Item.Worker>()
                .single()
                .event
                .replaceFirstChar { it.uppercase() }
                .take(8),
        )
        assertEquals("fox was stopped", c.items.filterIsInstance<Item.Note>().single().text)
        assertEquals("~/x", home("/home/me/x"))
    }

    @Test
    fun userImages() {
        val c = Chat(utc)
        c.add(ev("user", "text" to "", "images" to arr("a.jpg", "b.png")))
        assertEquals(listOf("a.jpg", "b.png"), (c.items.last() as Item.Msg).images)
    }

    @Test
    fun localAttachments() {
        val c = Chat(utc)
        val pic = """{"path":"/home/me/a.jpg","name":"a.jpg","size":2048,"kind":"image"}"""
        val denied = """{"name":"key.pem","kind":"file","denied":true}"""
        c.add(ev("user", "text" to "", "attachments" to arr(JSONObject(pic), JSONObject(denied))))
        assertEquals(
            listOf(
                LocalRef("/home/me/a.jpg", "a.jpg", 2048, "image"),
                LocalRef("", "key.pem", -1, "file"),
            ),
            (c.items.last() as Item.Msg).local,
        )
    }

    @Test
    fun files() {
        val c = Chat(utc)
        val f = """{"id":"ab12","name":"notes.txt","size":2048,"kind":"text"}"""
        c.add(ev("user", "text" to "", "files" to arr(JSONObject(f))))
        assertEquals(
            listOf(FileRef("ab12", "notes.txt", 2048, "text")),
            (c.items.last() as Item.Msg).files,
        )
        val file =
            """{"file":"cd34","name":"a.pdf","size":${3 shl 20},"kind":"pdf","caption":"c"}"""
        c.add(event("file", JSONObject(file)))
        assertEquals(
            Item.Sent(
                (c.items.last() as Item.Sent).key,
                FileRef("cd34", "a.pdf", 3L shl 20, "pdf"),
                "c",
                1_800_000_000.0,
            ),
            c.items.last(),
        )
        assertFalse(expired(1_800_000_000.0, now = 1_800_000_000.0 + 29 * 86400))
        assertTrue(expired(1_800_000_000.0, now = 1_800_000_000.0 + 31 * 86400))
        assertEquals("2 KB", sizeText(2048))
        assertEquals("3.0 MB", sizeText(3L shl 20))
    }

    @Test
    fun artifacts() {
        val c = Chat(utc)
        val artifact =
            """{"artifact":"0123456789abcdef0123456789abcdef","title":"Demo Graph","kind":"svg","size":4096,"url":"/api/artifacts/0123456789abcdef0123456789abcdef","from":"worker-1","worker":"w1"}"""
        c.add(event("artifact", JSONObject(artifact)))
        val item = c.items.last() as Item.Artifact
        assertEquals(
            ArtifactRef(
                "0123456789abcdef0123456789abcdef",
                "Demo Graph",
                "svg",
                4096L,
                "/api/artifacts/0123456789abcdef0123456789abcdef",
            ),
            item.artifact,
        )
        assertEquals("worker-1", item.from)
        assertEquals("w1", item.worker)
        assertEquals("showed you an artifact", phrase("mcp__seimei__show_artifact", 1))
        assertEquals("showed you 2 artifacts", phrase("mcp__seimei__show_artifact", 2))
    }

    @Test
    fun sessionTimelineEvents() {
        val c = Chat(utc)
        val tool1 =
            """{"id":"u-2:0","type":"tool","name":"Read","tool_id":"r","summary":"a","t":1800000001.0}"""
        val tool2 =
            """{"id":"u-3:0","type":"tool","name":"Bash","tool_id":"b","summary":"make","t":1800000002.0}"""
        c.addAll(
            JSONObject("""{"id":"u-1","type":"user","text":"go","t":1800000000.0}"""),
            JSONObject(tool1),
            JSONObject("""{"type":"tool_result","tool_id":"r","text":"x"}"""),
            JSONObject(tool2),
        )
        val a = c.items.filterIsInstance<Item.Activity>().single()
        assertEquals("su-2:0", a.key)
        assertEquals("Read a file, running a command", activityLabel(a.calls, "b"))
        assertEquals("Read a file, running a command", activityLabel(a.calls))
        assertTrue(c.items.map { it.key }.toSet().size == c.items.size)
    }

    @Test
    fun agentRows() {
        val now = System.currentTimeMillis() / 1000.0
        val seen = JSONObject()
        val busy =
            """{"pid":7,"name":"gardener","status":"busy","since":$now,"project":"plants","doing":{"tool":"Bash","what":"make","since":${now - 250}}}"""
        val r = fromSession(JSONObject(busy), seen)
        assertEquals("work", r.state)
        assertEquals("make 4m", r.line)
        val asking = """{"pid":8,"name":"q","status":"waiting","question":true,"ask":"Keep 4?"}"""
        assertEquals(
            "ask" to "Keep 4?",
            fromSession(JSONObject(asking), seen).let { it.state to it.line },
        )
        val prompt =
            """{"pid":9,"name":"p","status":"waiting","waiting_text":"Waiting for your OK to run Bash"}"""
        assertEquals("Waiting for your OK to run Bash", fromSession(JSONObject(prompt), seen).line)
        assertEquals(
            "Waiting on the server",
            fromSession(JSONObject("""{"pid":11,"status":"waiting"}"""), seen).line,
        )
        val idle = """{"pid":10,"name":"i","status":"idle","line":"Done.","context":41}"""
        assertEquals(41, fromSession(JSONObject(idle), seen).context)
        assertNull(fromSession(JSONObject(prompt), seen).context)
        val w =
            """{"id":"w1","name":"dot","state":"running","doing":{"name":"Edit","summary":"router.cpp"}}"""
        assertEquals("Editing a file: router.cpp", fromWorker(JSONObject(w)).line)
        val rawIdle =
            """{"pid":99,"name":"vibe ea16d9e9","kind":"vibe","status":"idle","since":$now,"active":$now,"session_id":"ea16d9e9"}"""
        val formatted = fromSession(JSONObject(rawIdle), seen)
        assertEquals("Untitled Vibe", formatted.name)
        assertEquals("Idle in terminal", formatted.line)
        assertFalse(formatted.fresh)
        assertTrue(formatted.untitled)
        val rawProj =
            """{"pid":100,"name":"vibe 7e4d594f","kind":"vibe","project":"orchard","status":"idle","since":$now,"active":$now,"line":"Ready"}"""
        val withProj = fromSession(JSONObject(rawProj), seen)
        assertEquals("orchard (Vibe)", withProj.name)
        assertFalse(withProj.untitled)
    }

    @Test
    fun peerMessageStripsPrefixAndCarriesSender() {
        val c = Chat(utc)
        c.add(peerUser("[from peer gate (w2), hop 1/6]\nCheck the schema.", "w2", "gate", 1, 6))
        val hop = c.items.filterIsInstance<Item.Hop>().single()
        assertEquals("gate", hop.from)
        assertEquals("peer", hop.to)
        assertFalse(hop.isChannel)
        assertEquals(1, hop.hop)
        assertEquals(6, hop.cap)
        assertEquals("Check the schema.", hop.text)
        assertEquals("messaged a peer", phrase("mcp__shikigami__message_peer", 1))
        assertEquals("sent 2 peer messages", phrase("mcp__shikigami__message_peer", 2))
        assertEquals("messaging a peer", doingPhrase("mcp__shikigami__message_peer"))
    }

    @Test
    fun projectTintsMatchTheWebPage() {
        checkTable(
            listOf(
                "weather" to Color(0xFF94E2D5),
                "plants" to Color(0xFFEBA0AC),
                "seimei" to Color(0xFFF9E2AF),
            )
        ) {
            tintOf(it, MOCHA)
        }
    }

    private fun lanes(vararg evs: JSONObject): Pair<Chat, Chat> {
        val asks = Asks()
        val chat = Chat(utc, asks = asks)
        val trail = Chat(utc, "t", asks)
        for (e in evs) if (e.inTraj()) {
            trail.add(e)
            chat.fold(e)
        } else chat.add(e)
        return chat to trail
    }

    @Test
    fun trajectoryFoldsIntoOneLine() {
        val (chat, trail) =
            lanes(
                user("go"),
                worker("done", "w1", "app-tester", "ok", lane = "t"),
                system("Session is back.", lane = "t"),
                worker("failed", "w2", "asr-bench", "no", lane = "t"),
                assistant("noted", lane = "t", turn = 5, why = "app-tester finished"),
            )
        assertEquals(
            "app-tester finished, asr-bench failed, and 1 more",
            chat.items.filterIsInstance<Item.Fold>().single().text,
        )
        assertTrue(chat.items.none { it is Item.Worker })
        assertEquals(2, trail.items.filterIsInstance<Item.Worker>().size)
        assertEquals(
            "after app-tester finished",
            trail.items.filterIsInstance<Item.Trig>().single().text,
        )
        assertEquals(5L, trail.items.filterIsInstance<Item.Msg>().single().reply)
        assertEquals("noted", trail.said[5L])
    }

    @Test
    fun aRunWithNothingToNameLeavesNoLine() {
        val quiet =
            arrayOf(
                tool("session_peek", "a", lane = "t", turn = 9, why = "notes waited 30 min"),
                event(
                    "tool_result",
                    JSONObject("""{"tool_id":"a","text":"idle","lane":"t","turn":9}"""),
                ),
                assistant(
                    "nothing for the user",
                    lane = "t",
                    turn = 9,
                    why = "notes waited 30 min",
                ),
            )
        val (chat, trail) = lanes(user("go"), *quiet)
        assertTrue(chat.items.none { it is Item.Fold })
        assertEquals(1, trail.items.filterIsInstance<Item.Msg>().size)
        val (named, _) =
            lanes(
                *quiet,
                worker("done", "w1", "dev", "ok", lane = "t"),
            )
        assertEquals("dev finished", named.items.filterIsInstance<Item.Fold>().single().text)
    }

    @Test
    fun anchorOnlyWhenSomethingSitsBetween() {
        val (chat, _) =
            lanes(
                user("first question"),
                assistant("right below", lane = "c", re = 1),
                worker("asking", "w1", "x", "which?"),
                assistant("after a card", lane = "c", re = 1),
            )
        val msgs = chat.items.filterIsInstance<Item.Msg>()
        assertNull(msgs[1].anchor)
        assertEquals(Anchor("first question", "e1", "c"), msgs[2].anchor)
    }

    @Test
    fun reportInTrajectorySettlesAskInChat() {
        val (chat, _) =
            lanes(
                worker("asking", "w1", "x", "which?"),
                worker("done", "w1", "x", "ok", lane = "t"),
            )
        assertEquals("Answered", chat.items.filterIsInstance<Item.Worker>().single().settled)
    }

    @Test
    fun aSettledAskFoldsWithNoNote() {
        val (chat, _) =
            lanes(
                worker("asking", "w1", "x", "which?"),
                worker("settled", "w1", "x", by = "seimei"),
                worker("asking", "w2", "y", "still?"),
                worker("settled", "w2", "y", by = "user"),
            )
        assertEquals(
            listOf("Answered", "Done"),
            chat.items.filterIsInstance<Item.Worker>().map { it.settled },
        )
        assertTrue(chat.items.none { it is Item.Note })
    }

    @Test
    fun quotedReplyShowsItsAnchor() {
        val (chat, _) = lanes(quotedUser("ship it", "app-tester is done", 9))
        assertEquals(
            Anchor("app-tester is done", "e9", "t"),
            chat.items.filterIsInstance<Item.Msg>().single().anchor,
        )
    }

    @Test
    fun archivedSearchShowsTheMatch() {
        val w =
            """{"id":"a1","name":"prefill-sweep","state":"done","archived":true,"task":"Sweep the prefill tiles and report the best","summary":"Report: pp2048 1612 ms at matched clock; GPU held 41 min"}"""
        val a = fromWorker(JSONObject(w))
        assertTrue(a.archived)
        val (line, at) = searchLine(a, "gpu")
        assertTrue(line.startsWith("…") && !line.startsWith("…12"))
        assertEquals("gpu", line.substring(at, at + 3).lowercase())
        assertEquals("Sweep the prefill tiles and report the best" to 10, searchLine(a, "prefill"))
        assertEquals(a.line to -1, searchLine(a, ""))
    }

    @Test
    fun repliesQuoteMessagesAndCards() {
        val c = Chat(utc)
        c.addAll(
            user("go"),
            assistant("On it."),
            worker("asking", "ab12", "npu-dma", "\nWhich branch?\nmore"),
            worker("summoned", "cd34", "x", "task"),
            approval("a1", "command", "delete a session", detail = "x", expires = 0.0),
        )
        val quotes = c.items.mapNotNull { it.quote("c") }
        assertEquals(
            listOf("On it.", "npu-dma asks: Which branch?", "seimei wants to delete a session"),
            quotes.map { it.text },
        )
        assertEquals(listOf(2L, 3L, 5L), quotes.map { it.id })
        assertNull(c.items.filterIsInstance<Item.Msg>().first { it.role == "user" }.quote("c"))
    }

    @Test
    fun userAnchorGoesToTheQuotedLane() {
        val c = Chat(utc)
        c.addAll(
            quotedUser("yes", "npu-dma finished: done", 7, "c"),
            quotedUser("old", "earlier", 3),
        )
        val a = c.items.filterIsInstance<Item.Msg>().map { it.anchor!! }
        assertEquals(listOf("c", "t"), a.map { it.lane })
        assertEquals("e7", a[0].goto)
    }

    @Test
    fun dayKeysStayUniqueOnBackwardClockJump() {
        val c = Chat(utc)
        val day2 = 1_800_000_000.0 + 86_400
        val day1 = 1_800_000_000.0
        c.addAll(
            user("before reboot", t = day2),
            user("pre-ntp clock", t = day1),
            user("after ntp sync", t = day2 + 60),
        )
        val days = c.items.filterIsInstance<Item.Day>()
        assertEquals(3, days.size)
        assertEquals(3, days.map { it.key }.toSet().size)
    }

    @Test
    fun liveInsertIndexHoistsAboveNewerUserAndPending() {
        val c = Chat(utc)
        val u1 = user("first")
        val u1Id = u1.getLong("id")
        c.add(u1)
        assertEquals(-1, c.liveInsertIndex(u1Id, hasPending = false))
        assertEquals(0, c.liveInsertIndex(u1Id, hasPending = true))
        val u2 = user("second")
        val u2Id = u2.getLong("id")
        c.add(u2)
        assertEquals(1, c.liveInsertIndex(u1Id, hasPending = false))
        c.add(assistant("reply 2", re = u2Id))
        assertEquals(-1, c.liveInsertIndex(u1Id, hasPending = false))
    }

    @Test
    fun missedSinceCountsHoistedRepliesAndIgnoresOlderPrepends() {
        val c = Chat(utc)
        val u1 = user("first")
        val u1Id = u1.getLong("id")
        c.add(u1)
        val u2 = user("second")
        c.add(u2)
        val leftMax = maxEventId(c.items.asReversed())
        assertEquals(u2.getLong("id"), leftMax)
        c.add(assistant("late reply 1", re = u1Id))
        assertEquals(1, missedSince(c.items.asReversed(), leftMax))
        val withOlder = listOf(Item.Msg("e0", "user", "old", emptyList(), 0.0)) + c.items
        assertEquals(1, missedSince(withOlder.asReversed(), leftMax))
    }

    @Test
    fun headerNamesActiveHarness() {
        checkTable(
            listOf<Pair<String, String?>>(
                "acp:codex" to "on codex",
                "acp:agy" to "on agy",
                "claude" to "on claude",
                "vibe" to "on vibe",
            )
        ) {
            harnessLabel(it)
        }
        assertNull(harnessLabel(""))
    }

    @Test
    fun lateReplyHoistsBeforeNextUserMessageWithoutBogusQuote() {
        val c = Chat(utc)
        c.add(user("turn N question"))
        val u1 = id
        c.addAll(
            tool("Bash", "t1", "ls"),
            user("how much sniping did it take"),
        )
        val u2 = id
        c.add(assistant("turn N answer", lane = "c", re = u1))
        val a1 = id
        c.addAll(
            toolResult("t1", "ok"),
            tool("Bash", "t2", "pwd"),
            ev("offer", "re" to a1, "lane" to "c"),
        )
        val rows = c.items.filter { it !is Item.Day }
        assertEquals(5, rows.size)
        assertEquals("turn N question", (rows[0] as Item.Msg).text)
        assertFalse((rows[1] as Item.Activity).calls[0].running)
        val reply = rows[2] as Item.Msg
        assertEquals("turn N answer", reply.text)
        assertNull(reply.anchor)
        assertTrue(reply.offer)
        assertEquals("how much sniping did it take", (rows[3] as Item.Msg).text)
        assertEquals("t2", (rows[4] as Item.Activity).calls[0].id)
        c.addAll(
            assistant("turn N+1 answer", lane = "c", re = u2),
            assistant("late unpinned after answered", lane = "c", re = u1),
            assistant("pinned back", lane = "c", re = u1, rePin = true),
        )
        val tail = c.items.filterIsInstance<Item.Msg>().takeLast(3)
        assertEquals(
            listOf("turn N+1 answer", "late unpinned after answered", "pinned back"),
            tail.map { it.text },
        )
        assertEquals("e$u1", tail[2].anchor?.goto)
    }

    @Test
    fun peerAndChannelHopsRenderAndFold() {
        val c = Chat(utc)
        val t = Chat(utc, lane = "t")
        val peer =
            """{"lane":"t","from_worker":"wa","from_name":"builder","to_worker":"wb","to_name":"gate","hop":1,"cap":6,"rotated":true,"channel":"swarm-a","text":"ready for review"}"""
        val chan =
            """{"lane":"t","channel":"swarm-a","from_worker":"wa","from_name":"builder","recipients":["gate","scout"],"hop":2,"cap":20,"text":"status update"}"""
        val peerEv = event("peer_message", JSONObject(peer))
        val chanEv = event("channel_message", JSONObject(chan))
        t.addAll(peerEv, chanEv)
        c.fold(peerEv)
        c.fold(chanEv)
        val hops = t.items.filterIsInstance<Item.Hop>()
        assertEquals(2, hops.size)
        assertEquals("builder", hops[0].from)
        assertEquals("gate", hops[0].to)
        assertFalse(hops[0].isChannel)
        assertTrue(hops[0].rotated)
        assertEquals("swarm-a", hops[0].channel)
        assertEquals("builder", hops[1].from)
        assertEquals("#swarm-a", hops[1].to)
        assertTrue(hops[1].isChannel)
        assertEquals(listOf("gate", "scout"), hops[1].recipients)
        val fold = c.items.filterIsInstance<Item.Fold>().single()
        assertTrue(fold.text, fold.text.contains("builder → gate"))
        val w = Chat(utc)
        w.add(
            peerUser(
                "[from #swarm-a - builder (wa), msg 1/20]\nhello team",
                "wa",
                "builder",
                1,
                20,
                channel = "swarm-a",
            )
        )
        val whop = w.items.filterIsInstance<Item.Hop>().single()
        assertEquals("#swarm-a", whop.to)
        assertEquals("hello team", whop.text)
    }

    @Test
    fun compactChatDropsFoldTrigAndMergesQuietRun() {
        val c = Chat(utc)
        c.addAll(
            user("check build"),
            tool("Bash", "t1", "cargo test"),
            ev("reasoning", "text" to "Running checks"),
            worker("summoned", "w1", "qa", "test", model = "opus", cwd = "/tmp"),
            worker("done", "w1", "qa", "ok", model = "opus", cwd = "/tmp"),
        )
        c.fold(worker("done", "w2", "other", "ok", lane = "t"))
        c.add(assistant("All green."))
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

    private fun links(s: AnnotatedString) =
        s.getLinkAnnotations(0, s.length).map { (it.item as LinkAnnotation.Url).url }

    @Test
    fun blocks() {
        val b =
            md.parse(
                "# Title\n\npara **bold** and `code`\nnext line\n\n- one\n- two\n  - nested\n\n1. a\n2. b\n\n```\nx < y\n```\n\n> quote\n\n---\n\n| a | b |\n|---|---|\n| 1 | 2 |"
            )
        assertEquals(
            listOf("Heading", "Para", "Bullets", "Bullets", "Code", "Quote", "Rule", "Table"),
            b.map { it::class.simpleName },
        )
        assertEquals("para bold and code\nnext line", (b[1] as Block.Para).text.text)
        val ul = b[2] as Block.Bullets
        assertEquals(2, ul.items.size)
        assertEquals(2, ul.items[1].size)
        assertTrue(ul.items[1][1] is Block.Bullets)
        assertTrue((b[3] as Block.Bullets).ordered)
        assertEquals("x < y", (b[4] as Block.Code).text)
        val t = b[7] as Block.Table
        assertEquals(listOf("a", "b"), t.head.map { it.text })
        assertEquals(listOf("1", "2"), t.rows[0].map { it.text })
    }

    @Test
    fun streamMatchesWholeParse() {
        val doc =
            "# Plan\r\n\nintro **bold** and \$a_1 + b_2\$ and a | pipe\n|---|---|\n| 1 | 2 |\n\n" +
                "\$\$\n\\sum_{i=1}^{n} \\frac{x_i}{2}\n\$\$\n\n\$\$x^2 + 1\$\$\n\n- one\n\n  more of one\n- two\n  1. sub\n\n" +
                "after the list\n> quote\n> on\n\n```kotlin\nval x = 1\n\nval y = 2\n```\n---\nsee [docs](https://x.org/a) *end*\n\n- a\n\n- b\n\ntext\na | b\n|-x is no table\n"
        val stream = MdStream(md)
        for (n in 0..doc.length) assertEquals(
            "prefix $n",
            md.parse(doc.take(n)),
            stream.parse(doc.take(n)),
        )
        assertEquals(md.parse("other\n\n- x"), stream.parse("other\n\n- x"))
    }

    @Test
    fun inlineLinks() {
        val s =
            md.inline(
                "see [the docs](https://x.org/a) or https://y.org/b. and snake_case_name, 2*3*4"
            )
        assertEquals("see the docs or https://y.org/b. and snake_case_name, 2*3*4", s.text)
        assertEquals(listOf("https://x.org/a", "https://y.org/b"), links(s))
    }

    @Test
    fun italicAndStrike() {
        val s = md.inline("*it* _also_ ~~gone~~ **b** *i*")
        assertEquals("it also gone b i", s.text)
        assertTrue(s.spanStyles.size >= 5)
    }

    @Test
    fun mathBlocksAndInline() {
        val b =
            md.parse(
                "Euler \$e^{i\\pi} + 1 = 0\$ and \\(\\alpha_1 + \\beta_2\\)\n\n\$\$\n\\sum_{i=1}^{n} \\frac{x_i}{2}\n\$\$\n\n\\[\n\\alpha \\to \\beta\n\\]"
            )
        assertEquals(listOf("Para", "Math", "Math"), b.map { it::class.simpleName })
        val p = b[0] as Block.Para
        assertTrue(p.text.text, p.text.text.contains("e^iπ + 1 = 0"))
        assertTrue(p.text.text, p.text.text.contains("α_1 + β_2"))
        assertTrue(formatMath((b[1] as Block.Math).tex).contains("∑"))
        assertTrue(formatMath((b[1] as Block.Math).tex).contains("(x_i)/(2)"))
        assertEquals("α → β", formatMath((b[2] as Block.Math).tex))
        assertEquals(
            "costs \$5 and \$10, or \$5-\$10, and \$x^2\$",
            md.inline("costs \$5 and \$10, or \$5-\$10, and `\$x^2\$`").text,
        )
    }

    @Test
    fun fileLinksAndLocalImages() {
        val s =
            md.inline(
                "see [math.js](file:///srv/my%20dir/math.js#L10-L20) and [plain](file:///tmp/a.txt)"
            )
        assertEquals("see math.js:10-20 and plain", s.text)
        assertEquals(
            listOf("file:///srv/my%20dir/math.js#L10-L20", "file:///tmp/a.txt"),
            links(s),
        )
        assertEquals(
            FileTarget("/srv/my dir/math.js", 10, 20),
            parseFileUri("file:///srv/my%20dir/math.js#L10-L20"),
        )
        val blocks = md.parse("before\n\n![shot](file:///tmp/shot.png)\n\nafter")
        assertEquals(listOf("Para", "LocalImage", "Para"), blocks.map { it::class.simpleName })
        assertEquals(Block.LocalImage("/tmp/shot.png", "shot"), blocks[1])
    }

    @Test
    fun pluginToolsPhraseLikeBefore() {
        assertEquals(
            phrase("mcp__seimei__browser_tabs", 1),
            phrase("mcp__browser__browser_tabs", 1),
        )
        checkTable(
            listOf(
                "mcp__desktop__screenshot" to "took a screenshot",
                "mcp__watch__watch_add" to "used watch add",
                "mcp__mytool__x_tool" to "used x tool",
                "mcp__seimei__workers" to "checked the shikigami",
                "mcp__seimei__archive" to "archived a shikigami",
                "mcp__seimei__ask" to "asked you a question",
            )
        ) {
            phrase(it, 1)
        }
        assertEquals("archived 2 shikigami", phrase("mcp__seimei__archive", 2))
    }

    @Test
    fun harnessModelsAndEffortsFallbackAndOverride() {
        val empty = parseHarnesses(null)
        assertEquals(MODELS, harnessModels(JSONObject(), empty.map))
        assertEquals(EFFORTS, harnessEfforts(JSONObject(), empty.map))
        val hello =
            """{"seimei":1,"name":"seimei","harnesses":{"default":"acp:agy","thread":"acp:plain","list":{"builtin":{"models":["opus","sonnet","haiku"],"default_model":"opus","effort":true,"efforts":["low","medium","high","xhigh","max"]},"acp:agy":{"models":["gemini-pro","gemini-flash"],"default_model":"gemini-pro","effort":false,"efforts":[]},"acp:plain":{"models":[],"default_model":"","effort":false,"efforts":[]}}}}"""
        val parsed = parseHarnesses(JSONObject(hello))
        assertEquals("agy", parsed.default)
        assertEquals("plain", parsed.thread)
        fun models(vararg kv: Pair<String, Any>) =
            harnessModels(obj(*kv), parsed.map, parsed.default)
        fun efforts(vararg kv: Pair<String, Any>) =
            harnessEfforts(obj(*kv), parsed.map, parsed.default)
        assertEquals(listOf("gemini-pro", "gemini-flash"), models("harness" to "acp:agy"))
        assertEquals(listOf("gemini-pro", "gemini-flash"), models("harness" to "agy"))
        assertEquals(emptyList<String>(), efforts("harness" to "acp:agy"))
        assertEquals(listOf("opus", "sonnet", "haiku"), models("model" to "opus"))
        assertEquals(EFFORTS, efforts("model" to "opus"))
        assertEquals(emptyList<String>(), models("harness" to "acp:plain"))
        assertEquals(emptyList<String>(), efforts("harness" to "acp:plain"))
        assertEquals(emptyList<String>(), harnessModels(JSONObject(), parsed.map, parsed.thread))
    }

    @Test
    fun animatedGifDetectionAndExtHelper() {
        val header = "GIF89a".toByteArray() + byteArrayOf(1, 0, 1, 0, 0, 0, 0)
        val gce = byteArrayOf(0x21, 0xF9.toByte(), 0x04, 0x00, 0x0A, 0x00, 0x00, 0x00)
        val frame = byteArrayOf(0x2C, 0, 0, 0, 0, 1, 0, 1, 0, 0x00, 0x02, 0x02, 0x4C, 0x01, 0x00)
        val trailer = byteArrayOf(0x3B)
        assertTrue(Seimei.isGifBytes(header + gce + frame + trailer))
        assertTrue(Seimei.isGifBytes(header + gce + frame + gce + frame + trailer))
        assertFalse(Seimei.isAnimatedGif(byteArrayOf(0x89.toByte()) + "PNG".toByteArray()))
        assertFalse(Seimei.isAnimatedGif(byteArrayOf()))
        assertEquals("file.gif", Seimei.nameWithExt("file", "image/gif"))
        assertEquals("clip.gif", Seimei.nameWithExt("clip.gif", "image/gif"))
        assertEquals("sticker.webp", Seimei.nameWithExt("sticker", "image/webp"))
    }
}
