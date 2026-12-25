// The OpenPlay Android project (docs/android-receiver-design.md, section 13).
rootProject.name = "openplay-android"

pluginManagement {
    repositories {
        // Google's Maven serves the Android Gradle plugin and its own tools only.
        google {
            content {
                includeGroupByRegex("com\\.android.*")
                includeGroupByRegex("com\\.google.*")
                includeGroupByRegex("androidx.*")
            }
        }
        gradlePluginPortal()
        mavenCentral()
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        // The app needs it for AAPT2 and lint, which AGP fetches as dependencies.
        google {
            content {
                includeGroupByRegex("com\\.android.*")
                includeGroupByRegex("com\\.google.*")
                includeGroupByRegex("androidx.*")
            }
        }
        mavenCentral()
    }
}

include(":core-protocol")
include(":core-net")
include(":core-crypto")
include(":core-abilities")
include(":core-links")
include(":core-notices")
include(":core-input")
include(":core-camera")
include(":core-drawing")
include(":core-reach")
include(":core-captions")
include(":core-airplay")
include(":core-sender")

// The app needs the Android SDK; the pure modules above do not, and must keep
// building and testing without it (the Mac, and the core-protocol/core-net CI job).
// So `:app` is part of the build only where an SDK is found: ANDROID_HOME,
// ANDROID_SDK_ROOT or `sdk.dir` in local.properties, as AGP itself looks for it.
// Without one, `./gradlew :app:...` fails with "project 'app' not found", never
// silently does nothing.
val sdkDir: String? =
    System.getenv("ANDROID_HOME")?.takeIf { it.isNotBlank() }
        ?: System.getenv("ANDROID_SDK_ROOT")?.takeIf { it.isNotBlank() }
        ?: file("local.properties").takeIf { it.isFile }?.let { f ->
            java.util.Properties().apply { f.inputStream().use { load(it) } }.getProperty("sdk.dir")
        }
if (sdkDir != null && file(sdkDir).isDirectory) {
    include(":app")
    // WebRTC (libwebrtc AAR) for receiving a cast: an Android library, so it needs the SDK too.
    include(":core-media")
}
