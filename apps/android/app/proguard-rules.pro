# Keep JNA classes and native bindings intact for UniFFI
-keep class com.sun.jna.** { *; }
-keepclassmembers class * extends com.sun.jna.** { *; }
-keep interface com.sun.jna.** { *; }
-dontwarn java.awt.**

# Keep generated UniFFI Kotlin bindings and error types
-keep class uniffi.kilat_core.** { *; }
-keepclassmembers class uniffi.kilat_core.** { *; }
-keep class * extends uniffi.kilat_core.KilatException { *; }

# Keep ZXing QR code encoder
-keep class com.google.zxing.** { *; }
