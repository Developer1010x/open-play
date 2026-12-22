package org.openplay.core.drawing

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.float
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import java.io.File
import kotlin.math.abs

/**
 * Replays fixtures/drawing/board.json, tidy.json and mapping.json, written by
 * crates/apps/openplay-receiver/src/window/annotate/fixtures.rs. A change to the
 * Rust rules or to this port makes one of these fail.
 *
 * Points are compared within a small tolerance where Rust and the JVM may
 * round differently in the last bit (`hypot`, `sin` and `cos` are libm in Rust
 * and double-then-float here); everything else, including which shape a stroke
 * is, how many points are kept and in which order, must be equal.
 */
class DrawingFixturesTest {
    private val dir: File by lazy {
        val path = System.getProperty("openplay.fixtures")
            ?: error("openplay.fixtures is not set; run the tests through Gradle")
        File(path, "drawing").also { require(it.isDirectory) { "no fixtures at $it" } }
    }

    private fun load(name: String): JsonObject = Json.parseToJsonElement(File(dir, name).readText()).jsonObject

    private fun JsonElement.point() = jsonArray.let { Point(it[0].jsonPrimitive.float, it[1].jsonPrimitive.float) }

    private fun JsonElement.points() = jsonArray.map { it.point() }

    private fun JsonElement.rect() = jsonArray.map { it.jsonPrimitive.float }.let { Rect.fromMinSize(it[0], it[1], it[2], it[3]) }

    private fun JsonElement.ids() = jsonArray.map { it.jsonPrimitive.long }

    private fun JsonElement.idOrNull() = takeIf { it != JsonNull }?.jsonPrimitive?.long

    private fun rgb(hex: String) = hex.removePrefix("#").toInt(16)

    private fun near(expected: Point, actual: Point, tol: Float, what: String) {
        assertTrue(
            abs(expected.x - actual.x) <= tol && abs(expected.y - actual.y) <= tol,
            "$what: expected $expected, got $actual",
        )
    }

    private fun nearAll(expected: List<Point>, actual: List<Point>, tol: Float, what: String) {
        assertEquals(expected.size, actual.size, "$what: number of points")
        expected.zip(actual).forEachIndexed { i, (e, a) -> near(e, a, tol, "$what[$i]") }
    }

    // ── Board ────────────────────────────────────────────────────────────────

    @Test
    fun `limits and pens match Rust`() {
        val f = load("board.json")
        val l = f.getValue("limits").jsonObject
        assertEquals(l.getValue("max_strokes").jsonPrimitive.int, Board.MAX_STROKES)
        assertEquals(l.getValue("max_points").jsonPrimitive.int, Board.MAX_POINTS)
        assertEquals(l.getValue("min_step").jsonPrimitive.float, Board.MIN_STEP)
        assertEquals(l.getValue("pen_width").jsonPrimitive.float, Board.PEN_WIDTH)
        val pens = f.getValue("pens").jsonArray.map {
            Pen(it.jsonObject.getValue("name").jsonPrimitive.content, rgb(it.jsonObject.getValue("colour").jsonPrimitive.content))
        }
        assertEquals(pens, Board.PENS)
    }

    private fun run(board: Board<Long>, step: JsonObject) {
        fun pic() = step.getValue("picture").rect()
        val tile = { step.getValue("tile").jsonPrimitive.long }
        when (val op = step.getValue("op").jsonPrimitive.content) {
            "pointer" -> board.pointer(tile(), pic(), step.getValue("at").takeIf { it != JsonNull }?.point())
            "stroke" -> {
                val t = tile()
                val p = pic()
                for (pt in step.getValue("points").points()) board.pointer(t, p, pt)
                board.pointer(t, p, null)
            }
            "set_drawing" -> board.setDrawing(step.getValue("on").jsonPrimitive.boolean)
            "set_pen" -> board.pen = step.getValue("pen").jsonPrimitive.int
            "set_tidy" -> board.tidy = step.getValue("on").jsonPrimitive.boolean
            "set_spotlight" -> board.spotlight = step.getValue("tile").idOrNull()
            "undo" -> board.undo()
            "clear" -> board.clear()
            "retain" -> board.retain(step.getValue("tiles").ids())
            "end_stroke_unless_shown" -> board.endStrokeUnlessShown(step.getValue("shown").ids())
            else -> error("unknown op $op")
        }
    }

    private fun check(board: Board<Long>, expected: JsonObject, where: String) {
        assertEquals(expected.getValue("drawing").jsonPrimitive.boolean, board.drawing, "$where: drawing")
        assertEquals(expected.getValue("pen").jsonPrimitive.int, board.pen, "$where: pen")
        assertEquals(expected.getValue("tidy").jsonPrimitive.boolean, board.tidy, "$where: tidy")
        assertEquals(expected.getValue("spotlight").idOrNull(), board.spotlight, "$where: spotlight")
        assertEquals(expected.getValue("active").idOrNull(), board.active, "$where: active")
        assertEquals(expected.getValue("has_strokes").jsonPrimitive.boolean, board.hasStrokes(), "$where: has_strokes")
        assertEquals(expected.getValue("history").ids(), board.history(), "$where: history")
        val tiles = expected.getValue("strokes").jsonArray.map { it.jsonObject }
        assertEquals(tiles.map { it.getValue("tile").jsonPrimitive.long }.toSet(), board.tilesWithStrokes(), "$where: tiles")
        for (t in tiles) {
            val id = t.getValue("tile").jsonPrimitive.long
            val want = t.getValue("strokes").jsonArray.map { it.jsonObject }
            val got = board.strokesOn(id)
            assertEquals(want.size, got.size, "$where: strokes on $id")
            want.zip(got).forEachIndexed { i, (w, g) ->
                val what = "$where: tile $id stroke $i"
                assertEquals(rgb(w.getValue("colour").jsonPrimitive.content), g.rgb, "$what colour")
                nearAll(w.getValue("points").points(), g.points, 1e-4f, "$what points")
                val head = w.getValue("head").takeIf { it != JsonNull }?.points()
                assertEquals(head == null, g.head == null, "$what head")
                if (head != null) nearAll(head, g.head!!, 1e-4f, "$what head")
            }
        }
    }

    @Test
    fun `board scripts give Rust's state after every step`() {
        val scripts = load("board.json").getValue("scripts").jsonArray.map { it.jsonObject }
        assertTrue(scripts.size >= 10)
        for (s in scripts) {
            val name = s.getValue("name").jsonPrimitive.content
            val board = Board<Long>()
            s.getValue("steps").jsonArray.forEachIndexed { i, el ->
                val step = el.jsonObject
                run(board, step)
                step["state"]?.let { check(board, it.jsonObject, "$name step $i (${step.getValue("op").jsonPrimitive.content})") }
            }
            check(board, s.getValue("final").jsonObject, "$name final")
        }
    }

    // ── Tidy ─────────────────────────────────────────────────────────────────

    @Test
    fun `tidy recognises the same shapes as Rust`() {
        val cases = load("tidy.json").getValue("cases").jsonArray.map { it.jsonObject }
        assertTrue(cases.any { it.getValue("expect") == JsonNull })
        val kinds = mutableSetOf<String>()
        for (c in cases) {
            val name = c.getValue("name").jsonPrimitive.content
            val got = Tidy.recognise(c.getValue("points").points())
            val expect = c.getValue("expect")
            if (expect == JsonNull) {
                assertEquals(null, got, "$name: Rust keeps it as drawn")
                continue
            }
            val e = expect.jsonObject
            val kind = e.getValue("kind").jsonPrimitive.content
            kinds += kind
            val tol = 1e-2f
            when (kind) {
                "line" -> {
                    got as? Shape.Line ?: error("$name: expected a line, got $got")
                    near(e.getValue("from").point(), got.from, tol, "$name from")
                    near(e.getValue("to").point(), got.to, tol, "$name to")
                }
                "arrow" -> {
                    got as? Shape.Arrow ?: error("$name: expected an arrow, got $got")
                    near(e.getValue("from").point(), got.from, tol, "$name from")
                    near(e.getValue("tip").point(), got.tip, tol, "$name tip")
                    nearAll(e.getValue("wings").points(), got.wings, tol, "$name wings")
                }
                "rectangle", "ellipse" -> {
                    val r = when (got) {
                        is Shape.Rectangle -> got.rect.takeIf { kind == "rectangle" }
                        is Shape.Ellipse -> got.rect.takeIf { kind == "ellipse" }
                        else -> null
                    } ?: error("$name: expected $kind, got $got")
                    near(e.getValue("min").point(), r.min, tol, "$name min")
                    near(e.getValue("max").point(), r.max, tol, "$name max")
                }
                else -> error("unknown kind $kind")
            }
            val (outline, head) = got!!.outline()
            nearAll(e.getValue("outline").points(), outline, tol, "$name outline")
            val wantHead = e.getValue("head").takeIf { it != JsonNull }?.points()
            assertEquals(wantHead == null, head == null, "$name head")
            if (wantHead != null) nearAll(wantHead, head!!, tol, "$name head")
        }
        assertEquals(setOf("line", "arrow", "rectangle", "ellipse"), kinds)
    }

    // ── Mapping ──────────────────────────────────────────────────────────────

    @Test
    fun `picture placement matches Rust exactly`() {
        val cases = load("mapping.json").getValue("picture_rect").jsonArray.map { it.jsonObject }
        assertTrue(cases.size > 100)
        for (c in cases) {
            val area = c.getValue("area").rect()
            val image = c.getValue("image").jsonArray.map { it.jsonPrimitive.float }
            val ppp = c.getValue("pixels_per_point").jsonPrimitive.float
            val got = Mapping.pictureRect(area, image[0], image[1], ppp)
            val want = c.getValue("picture").jsonArray.map { it.jsonPrimitive.float }
            assertEquals(want, listOf(got.min.x, got.min.y, got.width, got.height), "$c")
        }
    }

    @Test
    fun `normalise and back match Rust exactly`() {
        val cases = load("mapping.json").getValue("normalise").jsonArray.map { it.jsonObject }
        for (c in cases) {
            val pic = c.getValue("picture").rect()
            val n = Mapping.normalise(pic, c.getValue("pos").point())
            assertEquals(c.getValue("point").point(), n, "$c")
            assertEquals(c.getValue("back").point(), Mapping.denormalise(pic, n), "$c")
        }
    }
}
