# R8 rules for the board build only (app/build.gradle.kts, flavour "board").
#
# The board must not be able to capture (docs/android-receiver-design.md, 9b), and
# verifyBoard*NoCapture fails on any android.media.projection reference in its dex.
# libwebrtc's only such class is org.webrtc.ScreenCapturerAndroid (and its inner
# classes), which nothing of ours calls. These rules keep every other class whole,
# because libwebrtc's native code finds org.webrtc classes, methods and fields by
# name over JNI, and so does openplay_crypto_jni for org.openplay.core.crypto.
# R8 is a remover of dead classes here, not an optimiser.

-dontobfuscate
-dontoptimize

# Everything of ours, whole (JNI, and names the board check greps for).
-keep class org.openplay.** { *; }

# All of libwebrtc but its screen capturer and its camera capturers (Camera1*,
# Camera2*: the only classes that touch android.hardware.Camera and camera2,
# which the board check refuses since Camera Link, #191). Nothing else in
# libwebrtc refers to them.
-keep class !org.webrtc.ScreenCapturerAndroid,!org.webrtc.ScreenCapturerAndroid$*,!org.webrtc.Camera1*,!org.webrtc.Camera2*,org.webrtc.** { *; }
# libwebrtc's JNI helper: its native code looks up org.jni_zero.JniZero by name
# while the library loads, and aborts the app if R8 removed it (seen on the
# emulator, #188). The AAR ships no consumer rules, so keep the package whole.
-keep class org.jni_zero.** { *; }
-keepclasseswithmembernames class * {
    native <methods>;
}
-keepattributes *Annotation*,Signature,InnerClasses,EnclosingMethod,SourceFile,LineNumberTable

# libwebrtc refers to classes that are only on some Android versions or not shipped.
-dontwarn org.webrtc.**
-dontwarn org.jni_zero.**
