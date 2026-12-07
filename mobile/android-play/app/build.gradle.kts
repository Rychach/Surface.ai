// Surface for Android. The app shows the Surface web app
// (https://surface-marie.fly.dev/marie/) in its own web view, so the pages
// update whenever the server does, and adds what a web page cannot do:
// listening for "Hey Marie" in the background, keeping a conversation with
// Marie going with the screen off, reading the phone's notifications aloud
// when asked, and pausing or skipping whatever music app is playing.
//
// Signing: the key is never in the repository. Point these at it when building
// a release:
//   SURFACE_KEYSTORE=/path/to/play-upload.keystore
//   SURFACE_KEYSTORE_PASSWORD_FILE=/path/to/file-containing-the-password
// With neither set, `assembleRelease` produces an unsigned app (useful for CI).
plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

val keystorePath: String? = System.getenv("SURFACE_KEYSTORE")
val keystorePassword: String? = System.getenv("SURFACE_KEYSTORE_PASSWORD_FILE")?.let { file(it).readText().trim() }

android {
    namespace = "com.cloudsurf.surface"
    compileSdk = 36

    defaultConfig {
        applicationId = "com.cloudsurf.surface"
        // Android 12: the first with the notification and speech features used here.
        minSdk = 31
        targetSdk = 36
        // Raise versionCode by one for every upload to Play.
        versionCode = 3
        versionName = "2.0"
        // The only site the app shows or gives its abilities to.
        buildConfigField("String", "SURFACE_ORIGIN", "\"https://surface-marie.fly.dev\"")
        manifestPlaceholders["cleartext"] = "false"
    }

    signingConfigs {
        if (keystorePath != null && keystorePassword != null) {
            create("upload") {
                storeFile = file(keystorePath)
                storePassword = keystorePassword
                keyAlias = "surface-upload"
                keyPassword = keystorePassword
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            signingConfig = signingConfigs.findByName("upload")
        }
        // For development only: a separate app ("Surface dev") that talks to a
        // server on this computer (`adb reverse tcp:8795 tcp:8795`). It is the
        // only build that allows plain http, and it never ships.
        debug {
            applicationIdSuffix = ".debug"
            versionNameSuffix = "-dev"
            buildConfigField("String", "SURFACE_ORIGIN", "\"http://localhost:8795\"")
            manifestPlaceholders["cleartext"] = "true"
        }
    }

    buildFeatures { buildConfig = true }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions { jvmTarget = "17" }
}

dependencies {
    implementation("androidx.core:core-ktx:1.15.0")
    implementation("androidx.activity:activity-ktx:1.9.3")
    // The message channel between the app and the Surface pages, offered to that site only.
    implementation("androidx.webkit:webkit:1.12.1")
    testImplementation("junit:junit:4.13.2")
}
