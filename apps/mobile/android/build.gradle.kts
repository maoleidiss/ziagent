import java.io.File
import java.util.Properties

allprojects {
    repositories {
        google()
        mavenCentral()
    }
}

val detectedNdkVersion: String? = run {
    val propsFile = file("local.properties")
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

val newBuildDir: Directory =
    rootProject.layout.buildDirectory
        .dir("../../build")
        .get()
rootProject.layout.buildDirectory.value(newBuildDir)

subprojects {
    val newSubprojectBuildDir: Directory = newBuildDir.dir(project.name)
    project.layout.buildDirectory.value(newSubprojectBuildDir)
    plugins.withId("com.android.library") {
        detectedNdkVersion?.let { ver ->
            extensions.findByType(com.android.build.api.variant.LibraryAndroidComponentsExtension::class.java)
                ?.finalizeDsl { ext -> ext.ndkVersion = ver }
        }
    }
}
subprojects {
    project.evaluationDependsOn(":app")
}

tasks.register<Delete>("clean") {
    delete(rootProject.layout.buildDirectory)
}
