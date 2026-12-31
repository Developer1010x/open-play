package org.openplay.app.receive.captions

import android.os.ParcelFileDescriptor
import android.system.ErrnoException
import android.system.Os
import android.system.OsConstants
import android.system.StructPollfd
import java.io.IOException
import java.io.InterruptedIOException
import org.openplay.core.captions.PcmPipe

/** The writing end of a `ParcelFileDescriptor` pipe: `poll` before every write, so no write blocks. */
internal class FdPipe(private val write: ParcelFileDescriptor) : PcmPipe {
    override fun writable(timeoutMs: Int): Boolean {
        val poll = StructPollfd().apply {
            fd = write.fileDescriptor
            events = OsConstants.POLLOUT.toShort()
        }
        // A pipe with no reader reports POLLERR, which counts: the write then says so.
        return try {
            Os.poll(arrayOf(poll), timeoutMs) > 0
        } catch (e: ErrnoException) {
            throw IOException(e)
        }
    }

    override fun write(bytes: ByteArray) {
        var done = 0
        try {
            while (done < bytes.size) done += Os.write(write.fileDescriptor, bytes, done, bytes.size - done)
        } catch (e: ErrnoException) {
            throw IOException(e)
        } catch (e: InterruptedIOException) {
            throw IOException(e)
        }
    }

    override fun close() {
        runCatching { write.close() }
    }
}
