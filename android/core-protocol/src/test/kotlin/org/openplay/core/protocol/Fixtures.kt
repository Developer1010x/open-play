package org.openplay.core.protocol

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import java.io.File

/**
 * Reads the shared vectors from the repository's `fixtures/` directory. The path
 * comes from the `openplay.fixtures` system property, which core-protocol's
 * build.gradle.kts sets; the files are never copied into this project.
 */
object Fixtures {
    val dir: File by lazy {
        val path = System.getProperty("openplay.fixtures")
            ?: error("openplay.fixtures is not set; run the tests through Gradle")
        File(path).also { require(it.isDirectory) { "no fixtures directory at $it" } }
    }

    fun text(relative: String): String = File(dir, relative).readText()

    fun load(relative: String): JsonObject = Json.parseToJsonElement(File(dir, relative).readText()).jsonObject

    fun cases(file: JsonObject): List<JsonObject> = file.getValue("cases").jsonArray.map { it.jsonObject }
}

fun JsonObject.string(key: String): String = getValue(key).jsonPrimitive.content

fun JsonObject.optString(key: String): String? = (this[key] as? JsonPrimitive)?.takeIf { it.isString }?.content

fun JsonObject.array(key: String): JsonArray = getValue(key).jsonArray
