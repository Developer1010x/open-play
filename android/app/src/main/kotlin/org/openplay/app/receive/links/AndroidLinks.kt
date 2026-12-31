package org.openplay.app.receive.links

import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.os.Handler
import android.os.Looper
import android.os.PersistableBundle
import android.provider.MediaStore
import android.webkit.MimeTypeMap

import java.io.IOException
import java.nio.file.FileAlreadyExistsException
import java.nio.file.Files
import java.nio.file.Path
import org.openplay.core.links.files.DirectorySink
import org.openplay.core.links.pickup.LinkOpenException
import org.openplay.core.links.pickup.LinkOpener

/**
 * The device side of the links: the clipboard, opening a link, and where
 * received files are put. No storage permission is used: MediaStore lets an app
 * add to Downloads from API 29, and on 26–28 files stay in the app's own folder.
 */
object AndroidLinks {
    /** The folder inside Downloads (API 29+). */
    const val DOWNLOADS_FOLDER = "OpenPlay"

    /**
     * Where received files are put on Android [sdk], in words for the screen:
     * the saving code and the question before it both say this. [shared] is
     * false where the app has no folder of its own that the person can open.
     */
    fun savedIn(sdk: Int, packageName: String, shared: Boolean = true): String = when {
        sdk >= Build.VERSION_CODES.Q -> "Downloads/$DOWNLOADS_FOLDER"
        shared -> "this app's folder (Android/data/$packageName/files/Download)"
        else -> "this app's private storage"
    }

    /** The line of the files question that says where they go. */
    fun filesQuestion(savedIn: String) = "Each transfer still asks you first. Files go to $savedIn and are never opened."

    /** The exporter for this device's API level. */
    fun exporter(context: Context): ReceivedFiles.Exporter =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            MediaStoreExporter(context.applicationContext)
        } else {
            val external = context.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS)?.toPath()
            val base = external ?: context.filesDir.toPath().resolve("Received")
            AppFolderExporter(base, savedIn(Build.VERSION.SDK_INT, context.packageName, shared = external != null))
        }

    /** Text from a sender goes on the clipboard, marked sensitive so the system does not preview it. */
    fun platform(context: Context, log: (String) -> Unit): LinksHub.Platform {
        val app = context.applicationContext
        val main = Handler(Looper.getMainLooper())
        return object : LinksHub.Platform {
            override fun putOnClipboard(text: String) {
                main.post {
                    val clipboard = app.getSystemService(ClipboardManager::class.java) ?: return@post
                    val clip = ClipData.newPlainText("OpenPlay", text)
                    markSensitive(clip.description)
                    clipboard.setPrimaryClip(clip)
                    log("clipboard text from a sender put on the clipboard")
                }
            }

            override val opener = LinkOpener { url ->
                val intent = Intent(Intent.ACTION_VIEW, Uri.parse(url))
                    .addCategory(Intent.CATEGORY_BROWSABLE)
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                try {
                    app.startActivity(intent)
                } catch (_: ActivityNotFoundException) {
                    throw LinkOpenException("no app on this device opens web links")
                } catch (_: SecurityException) {
                    throw LinkOpenException("the system did not allow it")
                }
            }
        }
    }

    private fun markSensitive(description: ClipDescription) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            description.extras = PersistableBundle().apply { putBoolean(ClipDescription.EXTRA_IS_SENSITIVE, true) }
        }
    }

    /** What "Send clipboard" read: the text, and whether it carries the sensitive mark (API 33+). */
    class LocalClip(val text: String?, val sensitive: Boolean) {
        override fun toString() = "LocalClip(sensitive: $sensitive)"
    }

    /**
     * Reads the clipboard now. Android 10 and later let an app read it only while
     * it is on screen with focus, so this is called from a button press only.
     */
    fun readClipboard(context: Context): LocalClip {
        val clipboard = context.getSystemService(ClipboardManager::class.java) ?: return LocalClip(null, false)
        val clip = clipboard.primaryClip ?: return LocalClip(null, false)
        val sensitive = Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            clip.description.extras?.getBoolean(ClipDescription.EXTRA_IS_SENSITIVE, false) == true
        // Plain text only: no coercing a link or a file into text.
        val text = if (clip.itemCount > 0) clip.getItemAt(0).text?.toString() else null
        return LocalClip(text, sensitive)
    }

    private fun mimeOf(name: String): String {
        val dot = name.lastIndexOf('.')
        val ext = if (dot > 0) name.substring(dot + 1).lowercase() else ""
        return MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext) ?: "application/octet-stream"
    }

    /**
     * Downloads/OpenPlay through MediaStore (API 29+). A file is added as
     * pending, filled, then published; MediaStore gives it a free name, never
     * one in use. A folder the sender sent is a new folder: its name gets
     * " (1)"... if this app already put one of that name there.
     */
    @android.annotation.TargetApi(Build.VERSION_CODES.Q)
    class MediaStoreExporter(private val context: Context) : ReceivedFiles.Exporter {
        override val where = savedIn(Build.VERSION_CODES.Q, context.packageName)

        override fun export(transfer: Path, files: List<ReceivedFiles.VerifiedFile>): Int {
            val resolver = context.contentResolver
            val tops = HashMap<String, String>()
            var count = 0
            for (f in files) {
                val dirs = if (f.dirs.isEmpty()) {
                    f.dirs
                } else {
                    listOf(tops.getOrPut(f.dirs[0]) { freeTop(f.dirs[0]) }) + f.dirs.drop(1)
                }
                val relative = (listOf(Environment.DIRECTORY_DOWNLOADS, DOWNLOADS_FOLDER) + dirs).joinToString("/") + "/"
                val values = ContentValues().apply {
                    put(MediaStore.MediaColumns.DISPLAY_NAME, f.name)
                    put(MediaStore.MediaColumns.MIME_TYPE, mimeOf(f.name))
                    put(MediaStore.MediaColumns.RELATIVE_PATH, relative)
                    put(MediaStore.MediaColumns.IS_PENDING, 1)
                }
                val uri = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values)
                    ?: throw IOException("MediaStore did not add the file")
                try {
                    resolver.openOutputStream(uri, "w")?.use { out -> Files.copy(f.source, out) }
                        ?: throw IOException("MediaStore gave no stream")
                    resolver.update(uri, ContentValues().apply { put(MediaStore.MediaColumns.IS_PENDING, 0) }, null, null)
                } catch (e: Exception) {
                    resolver.delete(uri, null, null)
                    throw e as? IOException ?: IOException("the file could not be copied")
                }
                count++
            }
            return count
        }

        /** "Photos", or "Photos (1)"... if this app already has files under that folder. */
        private fun freeTop(name: String): String {
            for (n in 0 until 1000) {
                val candidate = if (n == 0) name else "$name ($n)"
                val prefix = "${Environment.DIRECTORY_DOWNLOADS}/$DOWNLOADS_FOLDER/$candidate/"
                val taken = context.contentResolver.query(
                    MediaStore.Downloads.EXTERNAL_CONTENT_URI,
                    arrayOf(MediaStore.MediaColumns._ID),
                    "${MediaStore.MediaColumns.RELATIVE_PATH} LIKE ? ESCAPE '\\'",
                    arrayOf(escapeLike(prefix) + "%"),
                    null,
                )?.use { it.count > 0 } ?: false
                if (!taken) return candidate
            }
            throw IOException("no free folder name was found")
        }

        private fun escapeLike(s: String) = s.replace("\\", "\\\\").replace("%", "\\%").replace("_", "\\_")
    }

    /**
     * The app's own folder (API 26–28): files are copied in, never over an
     * existing name, and each folder the sender sent is a new folder.
     */
    class AppFolderExporter(private val base: Path, override val where: String) : ReceivedFiles.Exporter {
        override fun export(transfer: Path, files: List<ReceivedFiles.VerifiedFile>): Int {
            Files.createDirectories(base)
            val tops = HashMap<String, Path>()
            var count = 0
            for (f in files) {
                var folder = base
                if (f.dirs.isNotEmpty()) {
                    folder = tops.getOrPut(f.dirs[0]) { newFolder(base, f.dirs[0]) }
                    for (d in f.dirs.drop(1)) {
                        folder = folder.resolve(d)
                        Files.createDirectories(folder)
                    }
                }
                copyNew(f.source, folder, f.name)
                count++
            }
            return count
        }

        private fun newFolder(parent: Path, name: String): Path {
            repeat(100) {
                val dest = DirectorySink.chooseDestination(parent, name)
                try {
                    return Files.createDirectory(dest)
                } catch (_: FileAlreadyExistsException) {
                }
            }
            throw IOException("no free folder name was found")
        }

        private fun copyNew(source: Path, folder: Path, name: String) {
            repeat(100) {
                val dest = DirectorySink.chooseDestination(folder, name)
                try {
                    // No REPLACE_EXISTING: a name taken meanwhile fails, and the next is tried.
                    Files.copy(source, dest)
                    return
                } catch (_: FileAlreadyExistsException) {
                }
            }
            throw IOException("no free name was found")
        }
    }
}
