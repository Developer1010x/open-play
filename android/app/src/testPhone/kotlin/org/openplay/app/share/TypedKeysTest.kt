package org.openplay.app.share

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.openplay.app.webcam.CameraEncoder

/**
 * [TypedKeys] (characters to US-keyboard evdev codes, every press released) and the
 * camera size and camera list that `CameraEncoder` picks.
 */
class TypedKeysTest {
    @Test
    fun `letters, digits and shifted characters map to US keyboard evdev codes`() {
        assertEquals(listOf(30 to true, 30 to false), TypedKeys.forChar('a'))
        assertEquals(listOf(42 to true, 30 to true, 30 to false, 42 to false), TypedKeys.forChar('A'))
        assertEquals(listOf(11 to true, 11 to false), TypedKeys.forChar('0'))
        assertEquals(listOf(42 to true, 3 to true, 3 to false, 42 to false), TypedKeys.forChar('@'))
        assertEquals(listOf(57 to true, 57 to false), TypedKeys.forChar(' '))
        assertEquals(listOf(53 to true, 53 to false), TypedKeys.forChar('/'))
        assertEquals(listOf(44 to true, 44 to false), TypedKeys.forChar('z'))
        assertEquals(listOf(52 to true, 52 to false), TypedKeys.forChar('.'))
    }

    @Test
    fun `a character a US keyboard cannot type sends nothing`() {
        assertTrue(TypedKeys.forChar('é').isEmpty())
        assertTrue(TypedKeys.forChar('\u0000').isEmpty())
    }

    @Test
    fun `every press is released and every code is on the host's key allowlist`() {
        for (c in (32..126).map { it.toChar() }) {
            val keys = TypedKeys.forChar(c)
            assertEquals(keys.count { it.second }, keys.count { !it.second }, "char $c")
            // keys.rs allowed_key: 1..=83 | 87 | 88 | 96..=98 | 100 | 102..=111 | 125 | 126
            assertTrue(keys.all { it.first in 1..83 }, "char $c")
        }
    }

    @Test
    fun `the camera size is the supported one nearest the wanted area, within the computer's limits`() {
        val sizes = listOf(3840 to 2160, 1920 to 1080, 1280 to 720, 640 to 480, 176 to 144, 4000 to 3000, 1279 to 720)
        assertEquals(1280 to 720, CameraEncoder.choose(sizes, 1280, 720))
        assertEquals(640 to 480, CameraEncoder.choose(sizes, 600, 400))
        assertEquals(null, CameraEncoder.choose(listOf(4000 to 3000, 100 to 100), 1280, 720))
    }

    @Test
    fun `every camera can be picked, also when a device calls both of them back`() {
        fun names(vararg facing: Int?) = CameraEncoder.name(facing.mapIndexed { i, f -> "$i" to f }).map { it.label }
        // LENS_FACING_FRONT is 0, LENS_FACING_BACK 1, LENS_FACING_EXTERNAL 2.
        assertEquals(listOf("Back", "Front"), names(1, 0))
        assertEquals(listOf("Back 1", "Back 2"), names(1, 1))
        assertEquals(listOf("Back 1", "Front", "Back 2", "Camera"), names(1, 0, 1, 2))
    }

    @Test
    fun `all cameras use a size they share, so the camera can change while it streams`() {
        val back = listOf(1920 to 1080, 1280 to 720, 1024 to 768)
        val front = listOf(1024 to 768, 640 to 480)
        assertEquals(1024 to 768, CameraEncoder.choose(CameraEncoder.common(listOf(back, front)), 1280, 720))
        assertEquals(back, CameraEncoder.common(listOf(back)))
        assertEquals(emptyList<Pair<Int, Int>>(), CameraEncoder.common(emptyList()))
    }
}
