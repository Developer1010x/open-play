// The Android app: two flavours of one app (docs/android-receiver-design.md,
// section 9b). `phone` receives and, later, shares its screen; `board` only
// receives, and its build must never be able to capture: no capture permission,
// no foreground service, no MediaProjection and no Share code
// (`org.openplay.app.share`, phone source set only). `verifyBoard*NoCapture`
// below checks the merged manifest and the dex of every board build, and `check`
// runs it.
import com.android.build.api.artifact.SingleArtifact
import java.util.zip.ZipFile
import javax.xml.parsers.DocumentBuilderFactory
import org.w3c.dom.Element

plugins {
    alias(libs.plugins.android.application)
}

android {
    namespace = "org.openplay"
    compileSdk = 36

    defaultConfig {
        applicationId = "org.openplay"
        // 26: java.nio.file and java.util.Base64, which core-net uses, arrive in
        // API 26 (api-versions.xml of android-36).
        minSdk = 26
        targetSdk = 36
        versionCode = 1
        versionName = "0.3.0-beta"
        // The platform's own runner, as in core-media: no test library.
        testInstrumentationRunner = "android.test.InstrumentationTestRunner"
        // The ABIs scripts/android-jni-build builds. libwebrtc also brings x86: such
        // a device would install the app and then have no pairing library.
        ndk {
            abiFilters += listOf("arm64-v8a", "armeabi-v7a", "x86_64")
        }
    }

    useLibrary("android.test.runner")
    useLibrary("android.test.base")

    flavorDimensions += "role"
    productFlavors {
        create("phone") {
            dimension = "role"
        }
        create("board") {
            dimension = "role"
            // A separate application id: both can be installed side by side,
            // and they are separate listings and signing paths (section 9b).
            applicationIdSuffix = ".board"
            // R8 (minify, turned on for every board variant below) removes
            // libwebrtc's ScreenCapturerAndroid, its only MediaProjection user,
            // and keeps everything else; verifyBoard*NoCapture then reads the
            // shrunk dex. Decision of 23 Dec 2026, design note section 17.1.
            proguardFiles("board-r8.pro")
        }
    }

    // Release signing, only when the environment names a keystore: release.yml
    // decodes it from the ANDROID_KEYSTORE_* secrets (docs/releasing.md). Without
    // one a release build is unsigned and the release attaches debug APKs. No
    // keystore or password is ever in the repository.
    val releaseKeystore = System.getenv("OPENPLAY_ANDROID_KEYSTORE")
    if (!releaseKeystore.isNullOrEmpty()) {
        signingConfigs {
            create("release") {
                storeFile = file(releaseKeystore)
                storePassword = System.getenv("OPENPLAY_ANDROID_KEYSTORE_PASSWORD")
                keyAlias = System.getenv("OPENPLAY_ANDROID_KEY_ALIAS")
                keyPassword = System.getenv("OPENPLAY_ANDROID_KEY_PASSWORD")
            }
        }
        buildTypes.getByName("release").signingConfig = signingConfigs.getByName("release")
    }

    buildFeatures {
        buildConfig = true
    }

    // libopenplay_crypto_jni.so is built into src/main/jniLibs by
    // scripts/android-jni-build (build output, gitignored). Extracted on install
    // so that Pairing.load finds it as a file in applicationInfo.nativeLibraryDir.
    packaging {
        jniLibs {
            useLegacyPackaging = true
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    testOptions {
        unitTests.all { it.useJUnitPlatform() }
    }
}

dependencies {
    // The receiver: core-net (server, identity, session; brings core-protocol and
    // the Gate) and core-crypto (the JNI pairing and paired-senders.json).
    implementation(project(":core-net"))
    implementation(project(":core-crypto"))
    // Reach (#200): the receiver's controller holds its switch in both flavours, but
    // only the phone has a page that turns it on (org.openplay.app.reach).
    implementation(project(":core-reach"))
    // "Receive from Apple devices": the Rust AirPlay receiver's Kotlin face.
    implementation(project(":core-airplay"))
    // Receiving a cast's media (#188): libwebrtc, the answerer and the video sink.
    // In the board build too: R8 strips libwebrtc's screen capturer there.
    implementation(project(":core-media"))
    // Quick Send, Shared Clipboard and Pick Up (#195-#197): grants and the ability prompt.
    // core-links comes with core-media (its data channels implement core-links' DataChannel).
    implementation(project(":core-abilities"))
    // Live captions of a cast's sound (#194): the rules and the recogniser's
    // controller. Both flavours; neither needs a permission for it.
    implementation(project(":core-captions"))
    // Notice Sync (#198) is phone only: the board never reads notifications.
    "phoneImplementation"(project(":core-notices"))
    // Share screen (#190, #192) is phone only: the sender's handshake and libwebrtc
    // to offer the screen. The board check refuses both packages in its dex.
    "phoneImplementation"(project(":core-sender"))
    "phoneImplementation"(libs.webrtc.android)
    // Touch control (#199) and Camera Link (#191) from the phone, during a share:
    // phone only, like the share they ride on.
    "phoneImplementation"(project(":core-input"))
    "phoneImplementation"(project(":core-camera"))

    testImplementation(platform(libs.junit.bom))
    testImplementation(libs.junit.jupiter)
    testRuntimeOnly(libs.junit.platform.launcher)
}

/**
 * Fails if a board build could capture the screen, the microphone or the camera:
 * a forbidden permission or any foreground service in the merged manifest, or a
 * MediaProjection or Share class in its dex. Also fails if R8 removed a class
 * that native code loads by name, which would crash the board at runtime.
 */
abstract class VerifyBoardNoCapture : DefaultTask() {
    @get:InputFile
    @get:PathSensitive(PathSensitivity.NONE)
    abstract val mergedManifest: RegularFileProperty

    @get:InputFiles
    @get:PathSensitive(PathSensitivity.NONE)
    abstract val apkDir: DirectoryProperty

    @get:OutputFile
    abstract val report: RegularFileProperty

    @TaskAction
    fun verify() {
        val problems = mutableListOf<String>()

        val doc = DocumentBuilderFactory.newInstance().apply { isNamespaceAware = true }
            .newDocumentBuilder().parse(mergedManifest.get().asFile)
        val androidNs = "http://schemas.android.com/apk/res/android"
        for (tag in listOf("uses-permission", "uses-permission-sdk-23")) {
            val nodes = doc.getElementsByTagName(tag)
            for (i in 0 until nodes.length) {
                val name = (nodes.item(i) as Element).getAttributeNS(androidNs, "name")
                if (name in FORBIDDEN_PERMISSIONS || name.startsWith("android.permission.FOREGROUND_SERVICE_")) {
                    problems += "manifest: <$tag android:name=\"$name\">"
                }
            }
        }
        val services = doc.getElementsByTagName("service")
        for (i in 0 until services.length) {
            val service = services.item(i) as Element
            val type = service.getAttributeNS(androidNs, "foregroundServiceType")
            if (type.isNotEmpty()) {
                problems += "manifest: foreground service ${service.getAttributeNS(androidNs, "name")} ($type)"
            }
        }

        val apks = apkDir.get().asFile.walk().filter { it.isFile && it.name.endsWith(".apk") }.toList()
        if (apks.isEmpty()) problems += "no APK found in ${apkDir.get().asFile}"
        for (apk in apks) {
            val missing = REQUIRED_DEX_TYPES.toMutableSet()
            ZipFile(apk).use { zip ->
                for (entry in zip.entries().asSequence().filter { it.name.endsWith(".dex") }) {
                    val dex = zip.getInputStream(entry).use { it.readBytes() }
                    for (type in FORBIDDEN_DEX_TYPES) {
                        if (indexOf(dex, type.toByteArray(Charsets.UTF_8)) >= 0) {
                            problems += "dex: ${apk.name}!${entry.name} refers to $type"
                        }
                    }
                    missing.removeAll { indexOf(dex, it.toByteArray(Charsets.UTF_8)) >= 0 }
                }
            }
            for (type in missing) problems += "dex: ${apk.name} lacks $type, which native code loads by name (board-r8.pro)"
        }

        val out = report.get().asFile
        if (problems.isNotEmpty()) {
            out.delete()
            throw GradleException(
                "The board build must not be able to capture (docs/android-receiver-design.md, 9b):\n  " +
                    problems.joinToString("\n  "),
            )
        }
        out.writeText("board build: no capture permission, foreground service, MediaProjection, camera, Share, Camera Link, Notice Sync or Reach page code\n")
    }

    private fun indexOf(haystack: ByteArray, needle: ByteArray): Int {
        outer@ for (i in 0..haystack.size - needle.size) {
            for (j in needle.indices) if (haystack[i + j] != needle[j]) continue@outer
            return i
        }
        return -1
    }

    companion object {
        // Names from android/Manifest$permission in the android-36 api-versions.xml.
        // Every FOREGROUND_SERVICE_* type is refused too (prefix check above).
        val FORBIDDEN_PERMISSIONS = setOf(
            "android.permission.RECORD_AUDIO",
            "android.permission.CAMERA",
            "android.permission.CAPTURE_AUDIO_OUTPUT",
            "android.permission.CAPTURE_VIDEO_OUTPUT",
            "android.permission.CAPTURE_SECURE_VIDEO_OUTPUT",
            "android.permission.FOREGROUND_SERVICE",
        )

        // Type descriptors as they appear in a dex string pool.
        val FORBIDDEN_DEX_TYPES = listOf(
            "Landroid/media/projection/",
            "Lorg/openplay/app/share/",
            "Lorg/openplay/core/sender/",
            // Notice Sync (#198): reading notifications is phone only.
            "Landroid/service/notification/NotificationListenerService;",
            "Lorg/openplay/app/notices/",
            "Lorg/openplay/core/notices/",
            // Camera Link (#191): the phone as a webcam. The board never opens a
            // camera: no Camera2 or Camera1 class, none of ours (libwebrtc's
            // camera capturers are removed by board-r8.pro).
            "Landroid/hardware/camera2/",
            "Landroid/hardware/Camera;",
            "Landroid/hardware/Camera\$",
            "Lorg/openplay/app/webcam/",
            "Lorg/openplay/core/camera/",
            // Not a capture: the board does not offer receiving through a relay
            // (#200), so it must not hold the page that turns Reach on.
            "Lorg/openplay/app/reach/",
        )

        // Classes found only by name from native code, so R8 cannot see they are
        // used. libwebrtc aborts the app on load without JniZero (#188, emulator).
        val REQUIRED_DEX_TYPES = listOf(
            "Lorg/jni_zero/JniZero;",
            "Lorg/webrtc/PeerConnectionFactory;",
            "Lorg/openplay/core/crypto/Pairing;",
        )
    }
}

androidComponents {
    // Minify every board variant, debug included, so the dex the check reads is
    // the shrunk one and holds no MediaProjection. The phone is not shrunk.
    beforeVariants(selector().withFlavor("role" to "board")) { variant ->
        variant.isMinifyEnabled = true
    }
    onVariants(selector().withFlavor("role" to "board")) { variant ->
        val name = "verify${variant.name.replaceFirstChar { it.uppercase() }}NoCapture"
        val task = tasks.register<VerifyBoardNoCapture>(name) {
            group = "verification"
            description = "Fails if the ${variant.name} build could capture (section 9b)."
            mergedManifest.set(variant.artifacts.get(SingleArtifact.MERGED_MANIFEST))
            apkDir.set(variant.artifacts.get(SingleArtifact.APK))
            report.set(layout.buildDirectory.file("reports/board-no-capture/${variant.name}.txt"))
        }
        tasks.named("check") { dependsOn(task) }
    }
}
