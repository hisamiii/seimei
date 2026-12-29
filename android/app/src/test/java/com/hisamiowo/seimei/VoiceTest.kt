package com.hisamiowo.seimei

import java.time.ZoneOffset
import kotlin.random.Random
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test

class VoiceTest {
    private val rnd = Random(11)

    private fun sound(ms: Int, db: Double) = sound(ms, db, rnd)

    private fun heard(echoMs: Int, echoDb: Double): Barge {
        val b = Barge()
        for (f in sound(1000, -55.0)) assertFalse(b.push(f, null))
        for (f in sound(echoMs, echoDb)) assertFalse("the echo is not the user", b.push(f, -20.0))
        return b
    }

    @Test
    fun theUserOverThePartnerBargesIn() {
        val b = heard(3000, -50.0)
        assertTrue(b.echo.toString(), b.echo in -31.0..-28.0)
        val fired = sound(400, -25.0).map { b.push(it, -20.0) }
        assertEquals(5, fired.indexOf(true))
        assertEquals(1, fired.count { it })
        assertTrue(b.talking())
    }

    @Test
    fun anEchoAsLoudAsThePartnerNeverBarges() {
        val b = heard(3000, -22.0)
        for (f in sound(1000, -22.0)) assertFalse(b.push(f, -20.0))
    }

    @Test
    fun aPauseRearmsIt() {
        val b = heard(3000, -50.0)
        assertEquals(1, sound(400, -25.0).count { b.push(it, -20.0) })
        sound(500, -50.0).forEach { b.push(it, -20.0) }
        assertEquals(1, sound(400, -25.0).count { b.push(it, -20.0) })
    }

    @Test
    fun nothingPlayingIsNoBarge() {
        val b = Barge()
        for (f in sound(1000, -55.0) + sound(1000, -20.0)) assertFalse(b.push(f, null))
        assertTrue(b.talking())
    }

    @Test
    fun theLearnedEchoStartsALittleHigher() {
        checkTable(
            listOf(null to Barge.ECHO_START, -30.0 to -27.0, 20.0 to Barge.ECHO_START),
            0.0,
        ) {
            Barge.learned(it)
        }
    }

    @Test
    fun thePlaylogKeepsTimeAndLevels() {
        val p = Playlog()
        assertEquals(100.0, p.push(0.5, -20.0, 100.0), 1e-9)
        assertEquals(100.5, p.push(0.5, -10.0, 100.1), 1e-9)
        checkTable(
            listOf(100.2 to -20.0, 100.6 to -10.0, 101.25 to -10.0),
            0.0,
        ) {
            p.level(it)!!
        }
        assertTrue(p.playing(100.9))
        assertTrue(p.busy(101.2))
        assertFalse(p.busy(101.31))
        assertNull(p.level(101.4))
        p.push(1.0, -20.0, 200.0)
        assertEquals(0.75, p.cut(200.25), 1e-9)
        assertFalse(p.busy(200.25))
    }

    private fun feed(j: Jitter, t0: Double, n: Int, late: Map<Int, Double> = emptyMap()): Double {
        for (i in 0 until n) j.arrived(0.02, t0 + i * 0.02 + (late[i] ?: 0.0))
        return t0 + (n - 1) * 0.02
    }

    private fun jitter(n: Int, late: Map<Int, Double> = emptyMap()): Pair<Jitter, Double> {
        val j = Jitter()
        return j to feed(j, 10.0, n, late)
    }

    @Test
    fun aSteadyReplyWaitsForTheShortestPrebuffer() {
        val (j, t) = jitter(50)
        assertEquals(0.0, j.lateMax, 1e-9)
        assertEquals(Jitter.MIN_S, j.target, 1e-9)
        assertFalse(j.ready(0.10, t))
        assertTrue(j.ready(0.16, t))
    }

    @Test
    fun lateChunksRaiseThePrebuffer() {
        val (j, _) = jitter(50, mapOf(30 to 0.12))
        assertEquals(0.12, j.lateMax, 1e-6)
        assertEquals(0.17, j.target, 0.01)
        feed(j, 20.0, 50, mapOf(10 to 0.5))
        assertEquals(Jitter.MAX_S, j.target, 1e-9)
        feed(j, 30.0, 1000)
        assertEquals(Jitter.MIN_S, j.target, 1e-9)
    }

    @Test
    fun aChunkFasterThanThePaceIsNoLag() {
        val j = Jitter()
        for (i in 0 until 100) j.arrived(0.02, 10.0 + i * 0.019)
        assertEquals(0.0, j.lateMax, 1e-9)
    }

    @Test
    fun aDrySpeakerMidReplyIsAStall() {
        val (j, t) = jitter(20)
        j.dried(t + 0.03)
        feed(j, t + 0.2, 20)
        assertEquals(1, j.stalls)
        assertTrue(j.target.toString(), j.target >= Jitter.MIN_S + Jitter.STEP_S - 1e-9)
        j.dried(20.0)
        feed(j, 21.0, 20)
        assertEquals(1, j.stalls)
    }

    @Test
    fun aShortReplyPlaysWithoutItsFullPrebuffer() {
        val (j, t) = jitter(3)
        assertFalse(j.ready(0.06, t + 0.05))
        assertTrue(j.ready(0.06, t + Jitter.END_S + 1e-6))
        assertFalse(j.ready(0.0, t + 1.0))
    }

    @Test
    fun aCutStartsANewReply() {
        val (j, t) = jitter(20)
        j.dried(t)
        j.cut()
        feed(j, t + 0.1, 20)
        assertEquals(0, j.stalls)
        assertEquals(0.0, j.lateMax, 1e-9)
    }

    private class Fake : Uplink.Out {
        var playDb: Double? = null
        var busy = false
        val sent = ArrayList<ShortArray>()
        var barges = 0

        override fun level() = playDb

        override fun busy() = busy

        override fun barge() {
            barges++
            busy = false
            playDb = null
        }

        override fun send(f: ShortArray) {
            sent += f
        }
    }

    private fun uplink(
        echo: Double = Barge.ECHO_START,
        gate: Boolean = true,
        muted: Boolean = false,
    ): Pair<Uplink, Fake> {
        val out = Fake()
        val up = Uplink(echo, out)
        up.gate = gate
        up.muted = muted
        return up to out
    }

    @Test
    fun theGateSendsSilenceUntilABarge() {
        val (up, out) = uplink()
        sound(1000, -55.0).forEach(up::push)
        out.playDb = -20.0
        out.busy = true
        sound(3000, -50.0).forEach(up::push)
        out.sent.clear()
        val voice = sound(200, -25.0)
        voice.forEach(up::push)
        assertEquals(1, out.barges)
        assertEquals(5, out.sent.takeWhile { f -> f.all { it == 0.toShort() } }.size)
        assertEquals(5 + 15 + 5, out.sent.size)
        assertTrue(out.sent.subList(15, 25).zip(voice).all { (a, b) -> a === b })
        assertTrue(up.gated >= 150)
    }

    @Test
    fun withTheEchoCancellerTheMicGoesUpLive() {
        val (up, out) = uplink(gate = false)
        sound(1000, -55.0).forEach(up::push)
        out.playDb = -20.0
        out.busy = true
        out.sent.clear()
        val f = sound(1000, -50.0)
        f.forEach(up::push)
        assertEquals(0, up.gated)
        assertTrue(out.sent.zip(f).all { (a, b) -> a === b })
    }

    @Test
    fun mutedSendsSilenceAndNeverBarges() {
        val (up, out) = uplink(echo = -30.0, muted = true)
        out.playDb = -20.0
        sound(2000, -10.0).forEach(up::push)
        assertEquals(0, out.barges)
        assertEquals(100, out.sent.size)
        assertTrue(out.sent.all { f -> f.all { it == 0.toShort() } })
        assertEquals(0f, up.mic)
    }

    @Test
    fun framesArePcm16LittleEndian() {
        val f = shortArrayOf(1, -2, 0x1234, Short.MIN_VALUE)
        val b = Voice.bytes(f)
        assertArrayEquals(byteArrayOf(1, 0, -2, -1, 0x34, 0x12, 0, -128), b)
        assertArrayEquals(f, Voice.samples(b))
        assertEquals(640, Voice.bytes(ShortArray(Voice.FRAME)).size)
    }

    @Test
    fun theSocketPathCarriesTheSpeed() {
        val paths =
            listOf(
                Triple(null, null, "api/voice/ws"),
                Triple(1.2, null, "api/voice/ws?speed=1.2"),
                Triple(3.0, null, "api/voice/ws"),
                Triple(null, "abc123", "api/voice/ws?call=abc123"),
                Triple(1.2, "abc123", "api/voice/ws?speed=1.2&call=abc123"),
            )
        for ((speed, call, want) in paths) assertEquals(want, Voice.path(speed, callId = call))
        assertEquals(
            "api/voice/ws?speed=1.2&resume=abc123",
            Voice.path(1.2, callId = "ignored", resume = "abc123"),
        )
        checkTable(listOf(null to 1.1, 1.3 to 0.9), 0.0) { Voice.nextSpeed(it) }
        checkTable(listOf(null to "1.0×", 1.2 to "1.2×")) { Voice.speedText(it) }
    }

    @Test
    fun messagesUpAndDown() {
        assertEquals("barge", JSONObject(Voice.up("barge")).getString("type"))
        val cases: List<Pair<String, VoiceMsg?>> =
            listOf(
                """{"type":"state","state":"listening"}""" to VoiceMsg.State("listening"),
                """{"type":"flush"}""" to VoiceMsg.Flush,
                """{"type":"saying","text":"Sure, "}""" to VoiceMsg.Saying("Sure, "),
                """{"type":"said","who":"partner","text":"Sure."}""" to
                    VoiceMsg.Said("partner", "Sure."),
                """{"type":"error","text":"no key"}""" to VoiceMsg.Error("no key"),
                """{"type":"mute","muted":true}""" to VoiceMsg.Mute(true),
            )
        checkTable(cases) { VoiceMsg.parse(it) }
        assertNull(VoiceMsg.parse("""{"type":"asking","request":"uptime"}"""))
        assertNull(VoiceMsg.parse("not json"))
    }

    @Test
    fun aCallInTheChat() {
        val c = Chat(ZoneOffset.UTC)
        val t = 1_800_000_000.0
        val e1 = """{"id":1,"type":"voice","who":"user","text":"what is the uptime","t":$t}"""
        val e2 = """{"id":2,"type":"voice","who":"partner","text":"Up 3 days.","t":${t + 3}}"""
        val e3 = """{"id":3,"type":"voice_end","secs":372,"t":${t + 700}}"""
        val e4 =
            """{"id":4,"type":"voice_summary","call":3,"summary":"Asked for the uptime.","t":${t + 720}}"""
        c.addAll(
            JSONObject(e1),
            JSONObject(e2),
            JSONObject(e3),
            JSONObject(e4),
        )
        assertEquals(listOf("Day", "Msg", "Msg"), c.items.map { it::class.simpleName })
        val (said, heard) = c.items.drop(1).map { it as Item.Msg }
        assertEquals("user" to "what is the uptime", said.role to said.text)
        assertEquals("assistant" to "Up 3 days.", heard.role to heard.text)
        assertTrue(said.voiced && heard.voiced)
    }

    @Test
    fun aDirectCallInTheChat() {
        val c = Chat(ZoneOffset.UTC)
        val t = 1_800_000_000.0
        val e1 =
            """{"id":1,"type":"user","voice":true,"spoken":true,"text":"is the build green","t":$t}"""
        val e2 = """{"id":2,"type":"assistant","re":1,"text":"Yeah, all green.","t":${t + 3}}"""
        val e3 = """{"id":3,"type":"assistant","text":"Something else.","t":${t + 4}}"""
        c.addAll(
            JSONObject(e1),
            JSONObject(e2),
            JSONObject(e3),
        )
        assertEquals(listOf("Day", "Msg", "Msg", "Msg"), c.items.map { it::class.simpleName })
        assertEquals(listOf(true, true, false), c.items.drop(1).map { (it as Item.Msg).voiced })
    }

    private fun through(f: Shelf?, hz: Double): Double {
        val s =
            ShortArray(16000) {
                (10000 * Math.sin(2 * Math.PI * hz * it / 16000)).toInt().toShort()
            }
        f?.run(s)
        return frameDb(s.copyOfRange(1600, s.size))
    }

    @Test
    fun shelfCutsTheHissAndKeepsTheVoice() {
        val voice = through(Shelf(), 300.0) - through(null, 300.0)
        val hiss = through(Shelf(), 7000.0) - through(null, 7000.0)
        assertTrue("voice moved $voice dB", Math.abs(voice) < 0.3)
        assertTrue("hiss cut $hiss dB", hiss < -3.0 && hiss > -4.5)
    }
}
