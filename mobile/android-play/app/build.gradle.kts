// Surface for Google Play: a Trusted Web Activity. It opens the Surface web
// app (https://surface-marie.fly.dev/marie/) full screen, with no browser
// bar, once Android has verified that the site and this app belong together
// (the site serves /.well-known/assetlinks.json naming this app's signing key).
//
// There is no app code here. Everything riders see comes from the server, so
// the app updates whenever the server does; a new Play release is only needed
// to change this wrapper (name, icon, start address).
//
// Signing: the key is never in the repository. Point these at it when building:
//   SURFACE_KEYSTORE                path to the keystore
//   SURFACE_KEYSTORE_PASSWORD_FILE  file holding its password
plugins {
    id("com.android.application")
}

val keystorePath: String? = System.getenv("SURFACE_KEYSTORE")
val keystorePassword: String? = System.getenv("SURFACE_KEYSTORE_PASSWORD_FILE")?.let { file(it).readText().trim() }

android {
    namespace = "com.cloudsurf.surface"
    compileSdk = 35

    defaultConfig {
        applicationId = "com.cloudsurf.surface"
        minSdk = 26
        targetSdk = 35
        // Raise versionCode by one for every upload to Play.
        versionCode = 1
        versionName = "1.0"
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
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

dependencies {
    implementation("com.google.androidbrowserhelper:androidbrowserhelper:2.5.0")
}
