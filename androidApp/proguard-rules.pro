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
# JNA and UniFFI generated bindings
-dontwarn java.awt.**
-keep class com.sun.jna.** { *; }
-keep class * implements com.sun.jna.** { *; }
-keepclassmembers class * extends com.sun.jna.Structure {
    public <fields>;
    public <methods>;
}
-keep class uniffi.velox_ffi.** { *; }
-keep class io.github.veloxmediastudio.velox.player.MpvNativeHelper {
    public static native <methods>;
}
-keep class io.github.veloxmediastudio.velox.player.MpvLibrary** { *; }
