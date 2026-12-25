import java.util.Properties

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("rust")
}

val tauriProperties = Properties().apply {
    val propFile = file("tauri.properties")
    if (propFile.exists()) {
        propFile.inputStream().use { load(it) }
    }
}

// Two apps from this project: the Client, which looks for a hub on the network, and
// RE-KORD LITE, which carries its own. A Gradle flavor would be the usual way, but the
// Tauri CLI calls tasks by fixed names, so it is a variable (client, the default, or
// lite) set by `scripts/android-build.sh --app`. Same namespace and same Kotlin; each
// has its folder (src/client, src/lite) for what the other must not even contain.
val rekordApp = providers.environmentVariable("REKORD_ANDROID_APP").orNull?.ifEmpty { null } ?: "client"
require(rekordApp in listOf("client", "lite")) { "REKORD_ANDROID_APP=$rekordApp: client or lite" }
val lite = rekordApp == "lite"

// The signing key is not in the repo: it is declared in gen/android/keystore.properties
// for the Client and in keystore-lite.properties for LITE, which the .gitignore files next
// to them keep out. If the file is missing, the release is signed with the SDK debug key:
// the APK is still optimized and installs right away (like the 5.0 APK), but it cannot be
// published on the Play Store, and updates later signed with the real key require
// uninstalling it. `scripts/android-lite-key.sh` creates the one of LITE.
val keystoreFile = rootProject.file(if (lite) "keystore-lite.properties" else "keystore.properties")
val keystore = Properties().apply {
    if (keystoreFile.exists()) {
        // As UTF-8: from a plain stream Java reads Latin-1, and the key is not found in a
        // folder with an accent in its name.
        keystoreFile.bufferedReader().use { load(it) }
    }
}

android {
    compileSdk = 36
    namespace = "app.rekord.client"
    defaultConfig {
        manifestPlaceholders["usesCleartextTraffic"] = "false"
        applicationId = if (lite) "app.rekord.lite" else "app.rekord.client"
        minSdk = 26
        targetSdk = 36
        versionCode = tauriProperties.getProperty("tauri.android.versionCode", "1").toInt()
        versionName = tauriProperties.getProperty("tauri.android.versionName", "1.0")
        buildConfigField("boolean", "LITE", lite.toString())
        // The languages of the page. The libraries bring about eighty; the Client keeps
        // them, for the dialogs of Google Cast.
        if (lite) resourceConfigurations += listOf("en", "it", "de")
    }
    signingConfigs {
        if (keystoreFile.exists()) {
            create("release") {
                keyAlias = keystore.getProperty("keyAlias")
                keyPassword = keystore.getProperty("keyPassword")
                // Path relative to gen/android, or absolute.
                storeFile = rootProject.file(keystore.getProperty("storeFile"))
                storePassword = keystore.getProperty("storePassword")
            }
        }
    }
    buildTypes {
        getByName("debug") {
            manifestPlaceholders["usesCleartextTraffic"] = "true"
            isDebuggable = true
            isJniDebuggable = true
            isMinifyEnabled = false
            packaging {                jniLibs.keepDebugSymbols.add("*/arm64-v8a/*.so")
                jniLibs.keepDebugSymbols.add("*/armeabi-v7a/*.so")
                jniLibs.keepDebugSymbols.add("*/x86/*.so")
                jniLibs.keepDebugSymbols.add("*/x86_64/*.so")
            }
        }
        getByName("release") {
            // The hub lives on the home network and is reached by typing an address like
            // http://192.168.1.20:7420: there is no certificate to get for a private IP, and
            // with the stock value (false) the release APK cannot talk to any hub.
            manifestPlaceholders["usesCleartextTraffic"] = "true"
            signingConfig = if (keystoreFile.exists()) {
                signingConfigs.getByName("release")
            } else {
                signingConfigs.getByName("debug")
            }
            isMinifyEnabled = true
            // What LITE does not use of the common resources.
            isShrinkResources = lite
            proguardFiles(
                *fileTree(".") { include("**/*.pro") }
                    .plus(getDefaultProguardFile("proguard-android-optimize.txt"))
                    .toList().toTypedArray()
            )
        }
    }
    // Over src/main, for both build types: a name in the app's folder replaces the
    // common one (the label).
    for (buildType in listOf("debug", "release")) {
        sourceSets.getByName(buildType) {
            manifest.srcFile("src/$rekordApp/AndroidManifest.xml")
            java.srcDir("src/$rekordApp/java")
            res.srcDir("src/$rekordApp/res")
        }
    }
    if (lite) sourceSets.getByName("test").java.srcDir("src/testLite/java")
    kotlinOptions {
        jvmTarget = "1.8"
    }
    buildFeatures {
        buildConfig = true
    }
}

rust {
    rootDirRel = "../../../"
}

dependencies {
    implementation("androidx.webkit:webkit:1.14.0")
    implementation("androidx.appcompat:appcompat:1.7.1")
    implementation("androidx.activity:activity-ktx:1.10.1")
    implementation("com.google.android.material:material:1.12.0")
    implementation("androidx.lifecycle:lifecycle-process:2.10.0")
    // MediaSessionCompat, MediaStyle and MediaButtonReceiver for the media notification.
    implementation("androidx.media:media:1.7.0")
    if (!lite) {
        // Native Google Cast (RekordCast.kt): same version as 5.0. The device picker
        // comes from androidx.mediarouter (the Cast SDK already pulls it in; it is
        // explicit here because RekordCast uses it directly). A Chromecast could not
        // reach the hub of LITE, which only listens inside the phone.
        implementation("com.google.android.gms:play-services-cast-framework:22.0.0")
        implementation("androidx.mediarouter:mediarouter:1.6.0")
    }
    testImplementation("junit:junit:4.13.2")
    androidTestImplementation("androidx.test.ext:junit:1.1.4")
    androidTestImplementation("androidx.test.espresso:espresso-core:3.5.0")
}

apply(from = "tauri.build.gradle.kts")

// The Tauri plugins of the last Rust build. A Gradle started by hand after building the
// other app would package the wrong ones, and the app would crash at the first start.
val hasScanner = rootProject.findProject(":tauri-plugin-barcode-scanner") != null
require(hasScanner != lite) {
    "The generated Gradle files belong to the other app: build with scripts/android-build.sh --app $rekordApp"
}
