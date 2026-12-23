package app.watchip.ui

import org.junit.Assert.assertEquals
import org.junit.Test

class PictureInPictureTest {
    @Test
    fun findsThePictureInsideTheView() {
        // A wide film on a 16:9 screen: bars above and below.
        assertEquals(listOf(0, 138, 1920, 941), letterbox(0, 0, 1920, 1080, 2.39f))
        // A 4:3 show: bars at the sides.
        assertEquals(listOf(240, 0, 1680, 1080), letterbox(0, 0, 1920, 1080, 4f / 3f))
        // Offsets are kept.
        assertEquals(listOf(10, 20, 170, 110), letterbox(10, 20, 170, 110, 16f / 9f))
        assertEquals(listOf(0, 0, 0, 0), letterbox(0, 0, 0, 0, 1.5f))
    }
}
