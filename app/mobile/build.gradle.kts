import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    alias(libs.plugins.multiplatform)
    alias(libs.plugins.androidLibrary)
    alias(libs.plugins.compose)
    alias(libs.plugins.composeCompiler)
}

kotlin {
    jvmToolchain(21)
    jvm()
    android {
        namespace = "ru.lavafrai.reader.mobile"
        compileSdk = libs.versions.compileSdk.get().toInt()
        minSdk = libs.versions.minSdk.get().toInt()
        compilerOptions.jvmTarget.set(JvmTarget.JVM_17)
        withHostTest {}
    }

    listOf(iosArm64(), iosSimulatorArm64()).forEach { target ->
        val triple = if (target.name == "iosArm64") "aarch64-apple-ios" else "aarch64-apple-ios-sim"
        val rustDir = rootProject.file("rust")
        val libraries = rustDir.resolve("target/$triple/release")
        val suffix = target.name.replaceFirstChar { it.uppercase() }
        val buildRust = tasks.register<Exec>("cargo$suffix") {
            workingDir(rustDir)
            commandLine("cargo", "build", "--locked", "--lib", "--release", "--target", triple)
        }
        target.compilations.getByName("main").cinterops.create("readerBridge") {
            includeDirs(rustDir.resolve("include"))
            extraOpts("-libraryPath", libraries.absolutePath)
        }
        tasks.matching { it.name == "cinteropReaderBridge$suffix" }.configureEach {
            dependsOn(buildRust)
            inputs.file(libraries.resolve("libfmc_reader_bridge.a"))
        }
        target.binaries.framework {
            baseName = "ReaderMobile"
            isStatic = true
        }
    }

    sourceSets {
        commonMain.dependencies {
            api(project(":shared"))
            api(libs.runtime)
            implementation(libs.foundation)
            implementation(libs.material3)
            implementation(libs.backhandler)
        }
        commonTest.dependencies {
            implementation(kotlin("test"))
        }
    }
}
