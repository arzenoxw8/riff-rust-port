plugins {
    id("com.android.application")
}

android {
    namespace = "io.github.arzenoxw8.riff"
    compileSdk = 36
    buildToolsVersion = "36.0.0"

    defaultConfig {
        applicationId = "io.github.arzenoxw8.riff"
        minSdk = 26
        targetSdk = 36
        versionCode = 2
        versionName = "1.1.0"
    }

    val keys = providers.environmentVariable("RIFF_ANDROID_KEYS").orNull
    if (keys != null) {
        signingConfigs.create("riff") {
            storeFile = file(keys)
            storePassword = providers.environmentVariable("RIFF_ANDROID_PASS").get()
            keyAlias = "riff"
            keyPassword = storePassword
        }
        buildTypes.getByName("release").signingConfig = signingConfigs.getByName("riff")
    }

    splits.abi {
        isEnable = true
        reset()
        include("arm64-v8a", "armeabi-v7a")
        isUniversalApk = false
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    sourceSets.getByName("main").java.srcDir("${providers.environmentVariable("GPUI_MOBILE").get()}/src/android/java")
}

dependencies {
    implementation("androidx.core:core:1.17.0")
    implementation("androidx.core:core-splashscreen:1.2.0")
}
