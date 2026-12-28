plugins {
    id("com.android.application")
    // The Flutter Gradle Plugin must be applied after the Android and Kotlin Gradle plugins.
    id("dev.flutter.flutter-gradle-plugin")
}

android {
    namespace = "com.kure29.neloa"
    compileSdk = flutter.compileSdkVersion
    ndkVersion = "28.2.13676358"

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    defaultConfig {
        // TODO: Specify your own unique Application ID (https://developer.android.com/studio/build/application-id.html).
        applicationId = "com.kure29.neloa"
        // You can update the following values to match your application needs.
        // For more information, see: https://flutter.dev/to/review-gradle-config.
        ndk { abiFilters += "arm64-v8a" }
        minSdk = maxOf(26, flutter.minSdkVersion)
        targetSdk = flutter.targetSdkVersion
        // Uses the version code from pubspec.yaml. When using split APKs, 1000 * ABI_VERSION
        // is added automatically by Flutter. (https://developer.android.com/studio/build/configure-apk-splits#configure-APK-versions)
        // You can force using the value of versionCode by specifying the `-P force-version-code-ignoring-abi=true`
        // flag during build.
        versionCode = flutter.versionCode
        versionName = flutter.versionName
    }

    buildTypes {
        release {
            // Keep the JNI class and method names used by the Rust library.
            isMinifyEnabled = false
            isShrinkResources = false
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

// Include the same permission-aware Wi-Fi Direct and Keystore implementations.
val nativeSources = tasks.register<Sync>("nativeSources") {
    from("../../../src-tauri/gen/android/app/src/main/java") {
        include("com/kure29/neloa/WifiDirectBridge.kt", "io/crates/keyring/Keyring.kt")
    }
    into(layout.buildDirectory.dir("generated/neloa/kotlin"))
}
android.sourceSets["main"].java.srcDir(layout.buildDirectory.dir("generated/neloa/kotlin").get().asFile)
val nativeLibs = layout.buildDirectory.dir("generated/neloa/libs")
val buildRust = tasks.register<Exec>("buildRust") {
    workingDir("../../rust")
    environment("ANDROID_NDK_HOME", android.sdkDirectory.resolve("ndk/28.2.13676358").absolutePath)
    commandLine("cargo", "ndk", "-t", "arm64-v8a", "--platform", "26", "-o",
        nativeLibs.get().asFile.absolutePath, "build", "--locked", "--release")
}
android.sourceSets["main"].jniLibs.srcDir(nativeLibs.get().asFile)
tasks.named("preBuild") { dependsOn(nativeSources, buildRust) }
