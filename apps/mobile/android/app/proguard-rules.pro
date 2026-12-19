# 保护 Kotlin <-> Rust JNI 桥梁及 AndroidManifest 入口组件
-keep class com.ziagent.mobile.net.ZiNetBridge { *; }
-keepclasseswithmembernames class * {
    native <methods>;
}
-keep class com.ziagent.mobile.MainActivity { *; }
-keep class com.ziagent.mobile.QrScannerActivity { *; }
-keep class com.ziagent.mobile.service.ZiLinkService { *; }
-keep class com.ziagent.mobile.receiver.** { *; }
-keep class com.ziagent.mobile.vault.** { *; }
-keep class androidx.core.content.FileProvider { *; }
-dontwarn io.flutter.embedding.**
