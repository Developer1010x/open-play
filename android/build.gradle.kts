plugins {
    alias(libs.plugins.kotlin.jvm) apply false
    // Declared here, not in app/, so AGP and the Kotlin Gradle plugin share one
    // class loader; AGP's built-in Kotlin then uses this KGP (2.5.0), not its
    // own default. Resolving it needs no SDK.
    alias(libs.plugins.android.application) apply false
    alias(libs.plugins.android.library) apply false
}
