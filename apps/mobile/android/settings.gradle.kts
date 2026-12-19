pluginManagement {
    val flutterSdkPath =
        run {
            val propsFile = file("local.properties")
            if (propsFile.exists()) {
                val properties = java.util.Properties()
                propsFile.inputStream().use { properties.load(it) }
                val sdk = properties.getProperty("flutter.sdk")
                if (!sdk.isNullOrBlank()) return@run sdk
            }
            System.getenv("FLUTTER_HOME")?.takeIf { it.isNotBlank() }
                ?: System.getenv("FLUTTER_ROOT")?.takeIf { it.isNotBlank() }
                ?: System.getenv("PATH")
                    ?.split(java.io.File.pathSeparatorChar)
                    ?.asSequence()
                    ?.map { java.io.File(it) }
                    ?.firstOrNull { dir ->
                        java.io.File(dir, "flutter").isFile || java.io.File(dir, "flutter.bat").isFile
                    }
                    ?.parentFile
                    ?.absolutePath
                ?: throw org.gradle.api.GradleException(
                    "Flutter SDK not found. Set flutter.sdk in android/local.properties, FLUTTER_HOME, or add flutter/bin to PATH."
                )
        }

    includeBuild("$flutterSdkPath/packages/flutter_tools/gradle")

    repositories {
        google()
        mavenCentral()
        gradlePluginPortal()
    }
}

plugins {
    id("dev.flutter.flutter-plugin-loader") version "1.0.0"
    id("com.android.application") version "9.3.1" apply false
    id("org.jetbrains.kotlin.android") version "2.4.20" apply false
}

include(":app")
