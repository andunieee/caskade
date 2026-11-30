import java.util.Properties

plugins {
    alias(libs.plugins.android.application)
}

/** The ABIs to build the Rust library for: `-PrustAbis=arm64-v8a,x86_64` adds the emulator's. */
val rustAbis = (findProperty("rustAbis") as String? ?: "arm64-v8a").split(',').map { it.trim() }

/**
 * The network compiled into the Rust library, never chosen in the app: `-Pnetwork=mainnet` for a
 * mainnet APK, `-Pnetwork=regtest` for local development. Mutinynet is the default.
 */
val network = (findProperty("network") as String? ?: "mutinynet").trim().lowercase()
require(network in setOf("mainnet", "mutinynet", "regtest")) {
    "network must be mainnet, mutinynet or regtest, not \"$network\""
}
val networkFeatures = when (network) {
    "mainnet" -> listOf("--no-default-features", "--features", "mainnet")
    "regtest" -> listOf("--no-default-features", "--features", "regtest")
    else -> listOf("--features", "mutinynet")
}
val appName = when (network) {
    "mainnet" -> "Caskade"
    "mutinynet" -> "Caskade Mutinynet"
    else -> "Caskade Regtest"
}

/** The version comes from the git tag, the same source as the release workflow and the app. */
val appVersion = run {
    val process = ProcessBuilder("git", "describe", "--tags", "--abbrev=0")
        .directory(rootProject.file(".."))
        .redirectErrorStream(true)
        .start()
    val output = process.inputStream.bufferedReader().use { it.readText() }.trim()
    if (process.waitFor() == 0 && output.isNotEmpty()) output.removePrefix("v") else "0.0.0"
}

android {
    namespace = "dev.caskade.wallet"
    compileSdk {
        version = release(36) {
            minorApiLevel = 1
        }
    }

    defaultConfig {
        applicationId = "dev.caskade.wallet"
        // Mainnet owns the base id; the other networks install side by side with it.
        if (network != "mainnet") applicationIdSuffix = ".$network"
        minSdk = 24
        targetSdk = 36
        versionName = appVersion
        // 0.1.2 -> 1002, 1.4.7 -> 1004007
        versionCode = appVersion.split(".").map { it.toInt() }
            .let { it[0] * 1_000_000 + it[1] * 1_000 + it[2] }
        manifestPlaceholders["appName"] = appName

        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        ndk {
            abiFilters += rustAbis
        }
    }

    packaging {
        // Compressed in the APK and extracted on install: the library is most of the download.
        jniLibs.useLegacyPackaging = true
    }

    // Signing, in order of precedence:
    //   1. ANDROID_KEYSTORE (path), ANDROID_KEYSTORE_PASSWORD, ANDROID_KEY_ALIAS and ANDROID_KEY_PASSWORD, as
    //      environment variables or gradle properties. CI sets these from the ANDROID_KEYSTORE_* secrets (release.yml).
    //   2. The signing properties file (storeFile, storePassword, keyAlias, keyPassword): android/keystore.properties
    //      if it exists, else the shared ~/android-release/signing.properties. Set ANDROID_SIGNING_PROPERTIES to use
    //      another path. This is what makes local builds use the stable key without exporting anything.
    // Both the debug and the release build use it when configured, so a debug APK can update a release one (and the
    // other way around) instead of carrying the machine-local debug certificate.
    // Without any of them both are signed with the debug key, so they install but cannot be updated from a build
    // signed by someone else. CI exports unset secrets as empty strings, so treat blank as missing.
    fun secret(name: String) =
        (System.getenv(name) ?: findProperty(name) as String?)?.takeIf { it.isNotBlank() }
    val signingProperties = secret("ANDROID_SIGNING_PROPERTIES")?.let { file(it) }
        ?: listOf(
            rootProject.file("keystore.properties"),
            file(System.getProperty("user.home")).resolve("android-release/signing.properties"),
        ).firstOrNull { it.isFile }
    val shared = signingProperties?.takeIf { it.isFile }?.let { propertiesFile ->
        Properties().apply { propertiesFile.inputStream().use { load(it) } }
    }
    val releaseKeystore = secret("ANDROID_KEYSTORE") ?: shared?.getProperty("storeFile")
    if (releaseKeystore != null) {
        val storePassword = secret("ANDROID_KEYSTORE_PASSWORD")
            ?: shared?.getProperty("storePassword")
            ?: error("$releaseKeystore is set but neither ANDROID_KEYSTORE_PASSWORD nor the signing properties file has the password")
        signingConfigs.create("release") {
            storeFile = file(releaseKeystore)
            this.storePassword = storePassword
            keyAlias = secret("ANDROID_KEY_ALIAS") ?: shared?.getProperty("keyAlias") ?: "caskade"
            // PKCS12 keystores use one password for the store and the key; JKS may have a separate one.
            keyPassword = secret("ANDROID_KEY_PASSWORD") ?: shared?.getProperty("keyPassword") ?: storePassword
        }
    }

    val appSigningConfig = signingConfigs.getByName(if (releaseKeystore != null) "release" else "debug")
    buildTypes {
        debug {
            signingConfig = appSigningConfig
        }
        release {
            isMinifyEnabled = false
            signingConfig = appSigningConfig
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro"
            )
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    buildFeatures {
        viewBinding = true
    }
}

tasks.register<Exec>("buildRustLibrary") {
    workingDir("../..")
    val androidHome = System.getenv("ANDROID_HOME") ?: System.getenv("ANDROID_SDK_ROOT") ?: ""
    environment("ANDROID_HOME", androidHome)
    environment("ANDROID_NDK_HOME", System.getenv("ANDROID_NDK_HOME") ?: "")
    // The newest platform installed: a build script of a dependency reads its android.jar.
    val jar = File("$androidHome/platforms").listFiles()?.filter { File(it, "android.jar").isFile }
        ?.maxByOrNull { it.name.substringAfter("android-").substringBefore('.').toIntOrNull() ?: 0 }
    if (jar != null) environment("ANDROID_JAR", "${jar}/android.jar")
    // cargo ndk copies every library in the target directory, which may be shared with other
    // projects: it writes to a staging directory, and only caskade's library is taken from there.
    commandLine(listOf("cargo", "ndk", "-o", "android/app/build/rustJniLibs/", "--platform", "24") +
        rustAbis.flatMap { listOf("-t", it) } +
        listOf("build", "--lib", "--release", "--locked") + networkFeatures)
}

tasks.register<Sync>("copyRustLibrary") {
    dependsOn("buildRustLibrary")
    from(layout.buildDirectory.dir("rustJniLibs")) {
        include(rustAbis.map { "$it/libcaskade.so" })
    }
    into("src/main/jniLibs")
}

tasks.named("preBuild") {
    dependsOn("copyRustLibrary")
}

dependencies {
    implementation(libs.androidx.core.ktx)
    implementation(libs.androidx.appcompat)
    implementation(libs.material)
    implementation(libs.androidx.constraintlayout)
    testImplementation(libs.junit)
    androidTestImplementation(libs.androidx.junit)
    androidTestImplementation(libs.androidx.espresso.core)
    implementation(libs.androidx.startup.runtime)
    implementation(libs.androidx.camera.camera2)
    implementation(libs.androidx.camera.lifecycle)
}
