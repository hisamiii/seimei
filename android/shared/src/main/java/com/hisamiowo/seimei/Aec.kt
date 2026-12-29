package com.hisamiowo.seimei
// The app's own echo canceller: webrtc AEC3, noise suppressor and high-pass filter
// (src/main/cpp/echo.cc), 16 kHz mono in 10 ms frames.
class Aec private constructor(private var h: Long) {
    private val pending = ShortArray(FRAME)
    private var have = 0

    fun far(s: ShortArray, off: Int = 0, n: Int = s.size) {
        var i = off
        val end = off + n
        while (i < end) {
            val k = minOf(FRAME - have, end - i)
            System.arraycopy(s, i, pending, have, k)
            have += k
            i += k
            if (have == FRAME) {
                nFar(h, pending, 0)
                have = 0
            }
        }
    }

    fun near(f: ShortArray, delayMs: Int) {
        var off = 0
        while (off + FRAME <= f.size) {
            nNear(h, f, off, delayMs)
            off += FRAME
        }
    }

    fun stats() = DoubleArray(4).also { nStats(h, it) }

    fun release() {
        if (h != 0L) nFree(h)
        h = 0
    }

    companion object {
        const val FRAME = 160

        fun make(): Aec? =
            try {
                System.loadLibrary("seimeiecho")
                nMake().takeIf { it != 0L }?.let(::Aec)
            } catch (e: UnsatisfiedLinkError) {
                null
            }

        @JvmStatic private external fun nMake(): Long

        @JvmStatic private external fun nFar(h: Long, f: ShortArray, off: Int)

        @JvmStatic private external fun nNear(h: Long, f: ShortArray, off: Int, delay: Int)

        @JvmStatic private external fun nStats(h: Long, out: DoubleArray)

        @JvmStatic private external fun nFree(h: Long)
    }
}
