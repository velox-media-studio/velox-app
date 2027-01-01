# Velox Android app R8 rules
# Native methods
-keepclasseswithmembernames,includedescriptorclasses class * {
    native <methods>;
}
# Enums
-keepclassmembers enum * {
    public static **[] values();
    public static ** valueOf(java.lang.String);
}
# Parcelable
-keepclassmembers class * implements android.os.Parcelable {
    public static final android.os.Parcelable$Creator CREATOR;
}
# @Keep
-keep @androidx.annotation.Keep class * { *; }
-keepclasseswithmembers class * {
    @androidx.annotation.Keep <methods>;
}
-keepclasseswithmembers class * {
    @androidx.annotation.Keep <fields>;
}
# kotlinx.serialization
-keepattributes *Annotation*, InnerClasses, Signature, Exceptions, EnclosingMethod
-keep,includedescriptorclasses class **$$serializer { *; }
-keepclassmembers class * implements kotlinx.serialization.KSerializer { *; }
-keepclassmembers @kotlinx.serialization.Serializable class ** {
    *** Companion;
    *** serializer(...);
}
-keepclasseswithmembers class ** {
    kotlinx.serialization.KSerializer serializer(...);
}
# androidx.window loads vendor extension classes by reflection at runtime.
-dontwarn androidx.window.**
# UniFFI Kotlin JNI bridge (native methods + JNI callback/lift targets).
# Unused user-facing uniffi.velox_ffi.* DTOs/wrappers remain free for R8 to shrink.
-keep class uniffi.* { *; }
-keep class uniffi.velox_ffi.uniffi.** { *; }
-keep class io.github.veloxmediastudio.velox.player.MpvNativeHelper {
    public static native <methods>;
}

# Strip verbose/debug/info Android logs in Release builds
-assumenosideeffects class android.util.Log {
    public static int v(...);
    public static int d(...);
    public static int i(...);
}
