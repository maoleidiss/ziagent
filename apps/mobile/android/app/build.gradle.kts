import java.io.File
import java.util.Properties

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("dev.flutter.flutter-gradle-plugin")
}

val detectedNdkVersion: String? = run {
    val propsFile = rootProject.file("local.properties")
    var sdkPath = System.getenv("ANDROID_HOME") ?: System.getenv("ANDROID_SDK_ROOT")
    if (propsFile.exists()) {
        val props = Properties()
        propsFile.inputStream().use { props.load(it) }
        props.getProperty("ndk.version")?.takeIf { it.isNotBlank() }?.let { return@run it }
        props.getProperty("sdk.dir")?.takeIf { it.isNotBlank() }?.let { sdkPath = it }
    }
    sdkPath?.let { path ->
        File(path, "ndk")
            .listFiles()
            ?.filter { it.isDirectory && File(it, "source.properties").exists() }
            ?.maxByOrNull { it.name }
            ?.name
    }
}

val releaseSigningProps = Properties().apply {
    val f = rootProject.file("key.properties")
    if (f.exists()) f.inputStream().use { load(it) }
}
val hasReleaseSigning = !releaseSigningProps.getProperty("storeFile").isNullOrBlank()

android {
    namespace = "com.ziagent.mobile"
    compileSdk = 37
    ndkVersion = detectedNdkVersion ?: flutter.ndkVersion

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    val resolvedTargetAbis: List<String>? =
        if (project.findProperty("split-per-abi")?.toString() != "true") {
            val rawTarget = project.findProperty("target-platform")?.toString()
            rawTarget?.split(",")?.mapNotNull {
                when (it.trim()) {
                    "android-arm64" -> "arm64-v8a"
                    "android-x64" -> "x86_64"
                    "android-arm" -> "armeabi-v7a"
                    else -> null
                }
            }?.takeIf { it.isNotEmpty() } ?: listOf("arm64-v8a")
        } else {
            null
        }

    defaultConfig {
        applicationId = "com.ziagent.mobile"
        minSdk = 26
        targetSdk = 37
        versionCode = flutter.versionCode
        versionName = flutter.versionName
        if (resolvedTargetAbis != null) {
            ndk {
                abiFilters.addAll(resolvedTargetAbis)
            }
        }
    }

    if (resolvedTargetAbis != null) {
        val nonTargetAbis = listOf("arm64-v8a", "armeabi-v7a", "x86_64", "x86")
            .filterNot { it in resolvedTargetAbis }
        if (nonTargetAbis.isNotEmpty()) {
            packaging {
                jniLibs {
                    for (abi in nonTargetAbis) {
                        excludes += "lib/$abi/**"
                    }
                }
            }
        }
    }

    sourceSets {
        getByName("main") {
            jniLibs.directories.add("src/main/jniLibs")
        }
    }

    signingConfigs {
        getByName("debug") {
            // 显式保留 v1 (JAR) + v2 + v3 签名：AGP 9 在 minSdk>=24 下默认关闭 v1/v3，
            // 会导致小米/HyperOS、荣耀 MagicOS、vivo 等国产 ROM 安装器读不到证书而报 null / 软件包无效。
            enableV1Signing = true
            enableV2Signing = true
            enableV3Signing = true
        }
        if (hasReleaseSigning) {
            create("release") {
                storeFile = file(releaseSigningProps.getProperty("storeFile"))
                storePassword = releaseSigningProps.getProperty("storePassword")
                keyAlias = releaseSigningProps.getProperty("keyAlias")
                keyPassword = releaseSigningProps.getProperty("keyPassword")
                enableV1Signing = true
                enableV2Signing = true
                enableV3Signing = true
            }
        }
    }

    buildTypes {
        release {
            // 正式签名：仓库外 key.properties + keystore 存在时用发布证书（开源分发包）；
            // 无本地签名材料时回退 debug 证书仅供本机自测，发布前必须配置正式证书。
            signingConfig = signingConfigs.getByName(if (hasReleaseSigning) "release" else "debug")
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro",
            )
        }
    }
}

kotlin {
    compilerOptions {
        jvmTarget = org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17
    }
}

flutter {
    source = "../.."
}

dependencies {
    implementation("androidx.core:core:1.17.0")
    implementation("com.google.zxing:core:3.5.3")
}
