package org.openplay.core.notices

import java.util.TreeSet

/** Why an app could not be allowed (`AllowError`, apps.rs). */
class AllowException private constructor(val full: Boolean, val invalid: NoticeError?, message: String) :
    IllegalArgumentException(message) {
    companion object {
        internal fun full() = AllowException(true, null, "the list of allowed apps is full")
        internal fun invalid(e: NoticeError) = AllowException(false, e, "invalid app id: ${e.message}")
    }
}

/**
 * Apps whose notices may leave the phone (`AppAllowList`, apps.rs). Empty by
 * default: nothing is sent until the person allows an app. At most
 * [NoticeLimits.MAX_ALLOWED_APPS]. Storing it is the caller's job.
 */
class AppAllowList {
    private val apps = TreeSet<String>()

    /** Allow one app. Allowing one already on the list is fine. @throws AllowException */
    fun allow(appId: String) {
        try {
            checkAppId(appId)
        } catch (e: NoticeException) {
            throw AllowException.invalid(e.error)
        }
        if (appId !in apps && apps.size >= NoticeLimits.MAX_ALLOWED_APPS) throw AllowException.full()
        apps.add(appId)
    }

    /** Stop allowing an app. Returns whether it was on the list. */
    fun disallow(appId: String): Boolean = apps.remove(appId)

    fun isAllowed(appId: String): Boolean = appId in apps

    val size: Int get() = apps.size

    fun isEmpty(): Boolean = apps.isEmpty()

    /** The allowed app ids, sorted, for a settings page. */
    fun toList(): List<String> = apps.toList()

    /** The count only: which apps a person has is not for logs. */
    override fun toString(): String = "AppAllowList(${apps.size} apps)"
}
