// SPDX-FileCopyrightText: 2019-2025 The Tauri Programme in the Commons Conservancy
// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: Apache-2.0 OR MIT

buildscript {
    repositories {
        google()
        mavenCentral()
    }
    dependencies {
        classpath("com.android.tools.build:gradle:9.3.1")
        classpath("org.jetbrains.kotlin:kotlin-gradle-plugin:2.2.10")
    }
}

allprojects {
    repositories {
        google()
        mavenCentral()
    }
}

tasks.register("clean").configure {
    delete("build")
}

