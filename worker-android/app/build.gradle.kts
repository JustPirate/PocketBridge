import org.gradle.api.GradleException
import java.util.Properties

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

val keystorePropertiesFile = rootProject.file("keystore.properties")
val keystoreProperties = Properties().apply {
    if (keystorePropertiesFile.exists()) {
        keystorePropertiesFile.inputStream().use { load(it) }
    }
}

fun resolveSigningParam(propKey: String, envKey: String): String? {
    val propVal = keystoreProperties.getProperty(propKey)?.trim()
    if (!propVal.isNullOrEmpty()) return propVal
    val envVal = System.getenv(envKey)?.trim()
    if (!envVal.isNullOrEmpty()) return envVal
    return null
}

val releaseStorePath = resolveSigningParam("storeFile", "POCKETBRIDGE_KEYSTORE_PATH")
val releaseStorePassword = resolveSigningParam("storePassword", "POCKETBRIDGE_KEYSTORE_PASSWORD")
val releaseKeyAlias = resolveSigningParam("keyAlias", "POCKETBRIDGE_KEY_ALIAS")
val releaseKeyPassword = resolveSigningParam("keyPassword", "POCKETBRIDGE_KEY_PASSWORD")

val releaseKeystoreFile = releaseStorePath?.let { path ->
    val candidate = file(path)
    if (candidate.exists()) candidate else rootProject.file(path)
}

val hasCompleteReleaseSigning =
    releaseKeystoreFile != null &&
        releaseKeystoreFile.exists() &&
        !releaseStorePassword.isNullOrEmpty() &&
        !releaseKeyAlias.isNullOrEmpty() &&
        !releaseKeyPassword.isNullOrEmpty()

val stagedJniLibsDir = layout.buildDirectory.dir("generated/jniLibs")

val ggmlAndroidBinDir: File? = listOfNotNull(
    System.getenv("POCKETBRIDGE_ANDROID_GGML_DIR")?.takeIf { it.isNotBlank() }?.let { file(it) },
    rootProject.file("../third_party/llama.cpp/build-android/bin")
).firstOrNull { dir ->
    dir.exists() && File(dir, "ggml-rpc-server").exists()
}

val stageGgmlRpcJniLibs by tasks.registering(Copy::class) {
    val outArm64Dir = stagedJniLibsDir.map { it.dir("arm64-v8a") }
    into(outArm64Dir)
    if (ggmlAndroidBinDir != null) {
        from(ggmlAndroidBinDir) {
            include("ggml-rpc-server")
            rename { "libggml_rpc_server.so" }
        }
        from(ggmlAndroidBinDir) {
            include("libggml*.so", "libomp.so")
        }
    }
    doFirst {
        outArm64Dir.get().asFile.mkdirs()
    }
}

android {
    namespace = "com.pocketbridge.worker"
    compileSdk = 35

    ndkVersion = "28.2.13676358"

    defaultConfig {
        applicationId = "com.pocketbridge.worker"
        minSdk = 26
        targetSdk = 35
        versionCode = 1
        versionName = "1.0.0"

        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"

        externalNativeBuild {
            cmake {
                cppFlags += listOf("-O3", "-flto", "-fvisibility=hidden")
                abiFilters += listOf("arm64-v8a")
            }
        }
    }

    sourceSets {
        getByName("main") {
            jniLibs.srcDir(stagedJniLibsDir)
        }
    }

    packaging {
        jniLibs {
            useLegacyPackaging = true
        }
    }

    lint {
        checkReleaseBuilds = true
        abortOnError = true
    }

    externalNativeBuild {
        cmake {
            path = file("src/main/cpp/CMakeLists.txt")
            version = "3.22.1"
        }
    }

    signingConfigs {
        create("release") {
            if (hasCompleteReleaseSigning) {
                storeFile = releaseKeystoreFile
                storePassword = releaseStorePassword
                keyAlias = releaseKeyAlias
                keyPassword = releaseKeyPassword
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro"
            )
            signingConfig = signingConfigs.getByName("release")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlinOptions {
        jvmTarget = "17"
    }

    buildFeatures {
        compose = true
        buildConfig = true
    }

    composeOptions {
        kotlinCompilerExtensionVersion = "1.5.14"
    }
}

tasks.named("preBuild").configure {
    dependsOn(stageGgmlRpcJniLibs)
}

gradle.taskGraph.whenReady {
    val buildingRelease = allTasks.any { task ->
        val name = task.name.lowercase()
        name.contains("release") && (
            name.contains("assemble") ||
                name.contains("package") ||
                name.contains("bundle") ||
                name.contains("sign") ||
                name.contains("validatesigning")
            )
    }
    if (buildingRelease && !hasCompleteReleaseSigning) {
        val missing = mutableListOf<String>()
        if (releaseStorePath.isNullOrEmpty()) {
            missing += "storeFile / POCKETBRIDGE_KEYSTORE_PATH"
        } else if (releaseKeystoreFile == null || !releaseKeystoreFile.exists()) {
            missing += "existing keystore file at '$releaseStorePath'"
        }
        if (releaseStorePassword.isNullOrEmpty()) missing += "storePassword / POCKETBRIDGE_KEYSTORE_PASSWORD"
        if (releaseKeyAlias.isNullOrEmpty()) missing += "keyAlias / POCKETBRIDGE_KEY_ALIAS"
        if (releaseKeyPassword.isNullOrEmpty()) missing += "keyPassword / POCKETBRIDGE_KEY_PASSWORD"
        throw GradleException(
            "Release build requires valid release signing credentials (debug fallback is disabled). " +
                "Provide worker-android/keystore.properties or POCKETBRIDGE_KEYSTORE_* env vars. Missing: ${missing.joinToString(", ")}"
        )
    }
}

dependencies {
    implementation(platform("androidx.compose:compose-bom:2024.06.00"))
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.ui:ui-tooling-preview")
    implementation("androidx.activity:activity-compose:1.9.0")
    implementation("androidx.lifecycle:lifecycle-runtime-ktx:2.8.3")
    implementation("androidx.core:core-ktx:1.13.1")

    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.8.1")
    implementation("com.google.code.gson:gson:2.11.0")

    debugImplementation("androidx.compose.ui:ui-tooling")

    testImplementation("junit:junit:4.13.2")
    testImplementation("com.google.truth:truth:1.4.2")
    testImplementation("org.jetbrains.kotlinx:kotlinx-coroutines-test:1.8.1")
}
