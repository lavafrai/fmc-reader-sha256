plugins {
    alias(libs.plugins.androidApplication)
    alias(libs.plugins.composeCompiler)
}

val targets = mapOf("arm64-v8a" to "aarch64-linux-android", "x86_64" to "x86_64-linux-android")
val releaseVersion = providers.environmentVariable("READER_BUILD_VERSION").orNull

android {
    namespace = "ru.lavafrai.reader.android"
    compileSdk = libs.versions.compileSdk.get().toInt()
    ndkVersion = "30.0.16248370"
    defaultConfig {
        applicationId = "ru.lavafrai.reader"
        minSdk = libs.versions.minSdk.get().toInt()
        targetSdk = libs.versions.compileSdk.get().toInt()
        versionCode = releaseVersion?.split('.')?.fold(0) { code, part -> code * 1000 + part.toInt() } ?: 1
        versionName = releaseVersion ?: "0.1.0"
        ndk { abiFilters += targets.keys }
    }
    buildFeatures.compose = true
    sourceSets["main"].jniLibs.directories.add("build/generated/readerJni")
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

val nativeRoot = rootProject.file("rust")
val ndk = providers.environmentVariable("ANDROID_NDK_HOME")
    .map { file(it) }
    .orElse(providers.provider {
        val local = rootProject.file(".local/android-ndk-r30")
        if (local.isDirectory) local
        else androidComponents.sdkComponents.sdkDirectory.get().asFile.resolve("ndk/${android.ndkVersion}")
    })
val host = System.getProperty("os.name").lowercase()
val hostTag = when {
    host.startsWith("windows") -> "windows-x86_64"
    host.startsWith("mac") -> "darwin-x86_64"
    else -> "linux-x86_64"
}
val api = libs.versions.minSdk.get()
val libraries = targets.map { (abi, triple) ->
    val compile = tasks.register<Exec>("cargo${abi.replace("-", "")}") {
        workingDir(nativeRoot)
        val suffix = if (host.startsWith("windows")) ".cmd" else ""
        val clang = ndk.get().resolve("toolchains/llvm/prebuilt/$hostTag/bin/$triple$api-clang$suffix")
        environment("CARGO_TARGET_${triple.uppercase().replace('-', '_')}_LINKER", clang.absolutePath)
        commandLine("cargo", "build", "--locked", "--release", "--lib", "--target", triple)
    }
    tasks.register<Sync>("jni${abi.replace("-", "")}") {
        dependsOn(compile)
        from(nativeRoot.resolve("target/$triple/release/libfmc_reader_bridge.so"))
        into(layout.buildDirectory.dir("generated/readerJni/$abi"))
    }
}
tasks.named("preBuild") { dependsOn(libraries) }

dependencies {
    implementation(project(":mobile"))
    implementation(libs.activity)
    implementation(libs.viewModel)
}
