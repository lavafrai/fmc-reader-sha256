import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    alias(libs.plugins.multiplatform)
    alias(libs.plugins.androidLibrary)
}

kotlin {
    jvmToolchain(21)
    jvm()
    android {
        namespace = "ru.lavafrai.reader.shared"
        compileSdk = libs.versions.compileSdk.get().toInt()
        minSdk = libs.versions.minSdk.get().toInt()
        compilerOptions.jvmTarget.set(JvmTarget.JVM_17)
        withHostTest {}
    }
    js { browser() }
    iosArm64()
    iosSimulatorArm64()

    sourceSets {
        commonMain.dependencies {
            api(libs.coroutines)
        }
        commonTest.dependencies {
            implementation(kotlin("test"))
            implementation(libs.coroutinesTest)
        }
        jvmMain { kotlin.srcDir("src/jniMain/kotlin") }
        androidMain { kotlin.srcDir("src/jniMain/kotlin") }
    }
}

val nativeRoot = rootProject.file("rust")
val host = providers.exec {
    commandLine("rustc", "-vV")
}.standardOutput.asText.get().lineSequence().first { it.startsWith("host: ") }.substringAfter("host: ")
val hostBin = nativeRoot.resolve("target/$host/debug")
val server = hostBin.resolve("examples/watch" + if (host.contains("windows")) ".exe" else "")

val buildTestBridge = tasks.register<Exec>("buildTestBridge") {
    workingDir(nativeRoot)
    commandLine("cargo", "build", "--locked", "--target", host, "--lib", "--example", "watch")
}

tasks.named<Test>("jvmTest") {
    dependsOn(buildTestBridge)
    environment("READER_SERVER", server.absolutePath)
    systemProperty("java.library.path", hostBin.absolutePath)
    inputs.files(server, hostBin.resolve(System.mapLibraryName("fmc_reader_bridge")))
}
