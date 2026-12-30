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
