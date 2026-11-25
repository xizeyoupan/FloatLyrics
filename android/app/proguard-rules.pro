# Kotlinx Serialization
-keepattributes *Annotation*, InnerClasses
-dontnote kotlinx.serialization.SerializationKt
-keep,includedescriptorclasses class com.lyricshover.android.protocol.**$$serializer { *; }
-keepclassmembers class com.lyricshover.android.protocol.** {
    *** Companion;
}
-keepclasseswithmembers class com.lyricshover.android.protocol.** {
    kotlinx.serialization.KSerializer serializer(...);
}

# OkHttp optional TLS providers
-dontwarn okhttp3.**
-dontwarn okio.**
-dontwarn javax.annotation.**
-dontwarn org.conscrypt.**
-dontwarn org.bouncycastle.**
-dontwarn org.openjsse.**
