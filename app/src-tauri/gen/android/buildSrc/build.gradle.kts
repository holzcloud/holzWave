// SPDX-FileCopyrightText: 2019-2025 The Tauri Programme in the Commons Conservancy
// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only AND (Apache-2.0 OR MIT)

plugins {
    `kotlin-dsl`
}

gradlePlugin {
    plugins {
        create("pluginsForCoolKids") {
            id = "rust"
            implementationClass = "RustPlugin"
        }
    }
}

repositories {
    google()
    mavenCentral()
}

dependencies {
    compileOnly(gradleApi())
    implementation("com.android.tools.build:gradle:9.3.1")
    // What buildSrc resolves is loaded before every build script, so it decides the Kotlin version of the whole build. Without
    // this line that is the 2.2.10 the Android Gradle plugin asks for, whatever the root build file names.
    implementation("org.jetbrains.kotlin:kotlin-gradle-plugin:2.5.0")
}

