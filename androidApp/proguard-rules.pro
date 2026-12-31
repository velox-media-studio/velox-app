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
# Keep core JNA runtime + reflection-accessed Structure/Library/Callback/PointerType
# types while letting R8 shrink and minify unused UniFFI Kotlin DTOs/wrappers and
# desktop-only com.sun.jna.win32 classes.
-dontwarn java.awt.**
-dontwarn com.sun.jna.win32.**
-keep class com.sun.jna.* { *; }
-keep class com.sun.jna.ptr.* { *; }
-keep class com.sun.jna.internal.* { *; }
-keep class * implements com.sun.jna.Library { *; }
-keep class * implements com.sun.jna.Callback { *; }
-keep class * implements com.sun.jna.CallbackProxy { *; }
-keep class * implements com.sun.jna.Structure$ByValue { *; }
-keep class * implements com.sun.jna.Structure$ByReference { *; }
-keep @com.sun.jna.Structure$FieldOrder class * {
    <fields>;
    <init>(...);
    <methods>;
}
-keep class * extends com.sun.jna.Structure {
    <fields>;
    <init>(...);
    public <methods>;
}
-keep class * extends com.sun.jna.PointerType { *; }
-keep class io.github.veloxmediastudio.velox.player.MpvNativeHelper {
    public static native <methods>;
}
-keep class io.github.veloxmediastudio.velox.player.MpvLibrary** { *; }

# Strip verbose/debug/info Android logs in Release builds
-assumenosideeffects class android.util.Log {
    public static int v(...);
    public static int d(...);
    public static int i(...);
}
