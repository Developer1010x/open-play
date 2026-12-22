// The OpenPlay Android project (docs/android-receiver-design.md, section 13).
// Only the plain-Kotlin modules exist so far; `app` waits for the Android SDK.
rootProject.name = "openplay-android"

pluginManagement {
    repositories {
        gradlePluginPortal()
        mavenCentral()
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        mavenCentral()
    }
}

include(":core-protocol")
include(":core-net")
include(":core-crypto")
include(":core-abilities")
include(":core-links")
include(":core-notices")
