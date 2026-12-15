plugins {
    id("com.android.application")
}

// Signing comes from tools/build_apk.sh through these properties; without
// them the release build stays unsigned.
val keystore = providers.gradleProperty("podstageKeystore").orNull

// The podstage version the APK was built from (src/podstage/__init__.py):
// versionName as is, versionCode as major * 10000 + minor * 100 + patch.
val podstageVersion = Regex("__version__ = \"((\\d+)\\.(\\d+)\\.(\\d+)[^\"]*)\"")
    .find(rootProject.file("../../src/podstage/__init__.py").readText())
    ?: error("no __version__ in src/podstage/__init__.py")

android {
    namespace = "io.github.slooock_dev.podstage"
    compileSdk = 37

    defaultConfig {
        applicationId = "io.github.slooock_dev.podstage"
        minSdk = 26
        targetSdk = 37
        versionCode = podstageVersion.groupValues.drop(2).map(String::toInt)
            .let { (major, minor, patch) -> major * 10000 + minor * 100 + patch }
        versionName = podstageVersion.groupValues[1]
    }

    signingConfigs {
        if (keystore != null) {
            create("local") {
                storeFile = file(keystore)
                storePassword = providers.gradleProperty("podstageStorePassword").get()
                keyAlias = providers.gradleProperty("podstageKeyAlias").get()
                keyPassword = providers.gradleProperty("podstageStorePassword").get()
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            if (keystore != null) signingConfig = signingConfigs.getByName("local")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

dependencies {
    implementation("androidx.webkit:webkit:1.18.0")
}
