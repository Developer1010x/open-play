package org.openplay.core.protocol

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test

/**
 * Replays fixtures/bitrate/trace.csv: [BitrateController] must give every answer the Rust controller gave over the
 * same samples.
 */
class BitrateControllerTest {
    /** Every answer of the Rust controller over the same samples. */
    @Test
    fun `answers as Rust does`() {
        val rows = Fixtures.text("bitrate/trace.csv").lines().filter { it.isNotBlank() && !it.startsWith("#") }
        assertTrue(rows.size > 200, "only ${rows.size} rows")
        var trace = ""
        var controller = BitrateController(1u)
        rows.forEachIndexed { i, row ->
            val f = row.split(',')
            if (f[0] != trace) {
                trace = f[0]
                controller = BitrateController(f[1].toUInt())
            }
            val hint = controller.update(NetworkSample(f[3].toLong(), f[4].toLong(), f[5].toDouble(), f[6].toLong(), f[2].toLong()))
            assertEquals(f[7], hint?.let { "${it.kbps} ${it.reason.wire}" } ?: "-", "row $i: $row")
        }
    }
}
