plugins {
    alias(libs.plugins.multiplatform)
}

kotlin {
    js {
        browser {
            commonWebpackConfig {
                outputFileName = "reader.js"
            }
        }
        binaries.executable()
    }

    sourceSets {
        jsMain.dependencies {
            implementation(project(":shared"))
        }
    }
}

val buildWasm = tasks.register<Exec>("buildWasm") {
    workingDir(rootProject.file("rust"))
    commandLine("cargo", "build", "--locked", "--release", "--target", "wasm32-unknown-unknown")
}

tasks.named<Copy>("jsProcessResources") {
    dependsOn(buildWasm)
    from(rootProject.file("rust/target/wasm32-unknown-unknown/release/fmc_reader_bridge.wasm"))
}
