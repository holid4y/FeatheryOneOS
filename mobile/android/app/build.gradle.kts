import java.util.Properties

plugins {
    id("featheryone.android.application")
    id("featheryone.android.compose")
    alias(libs.plugins.kotlin.serialization)
}

val signingFile = (System.getenv("FEATHERYONE_SIGNING_PROPERTIES")?.let(::File) ?: rootProject.file("keystore.properties"))
    .takeIf { it.isFile }
val signing = signingFile?.let { f -> Properties().apply { f.inputStream().use(::load) } }

android {
    namespace = "dev.featheryone.mobile"

    signingConfigs {
        if (signing != null) {
            create("release") {
                storeFile = File(signing.getProperty("storeFile"))
                storePassword = signing.getProperty("storePassword")
                keyAlias = signing.getProperty("keyAlias")
                keyPassword = signing.getProperty("keyPassword")
            }
        }
    }

    defaultConfig {
        applicationId = "dev.featheryone.mobile"
        versionCode = 7
        versionName = "1.0.0"
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"))
            signingConfig = signingConfigs.findByName("release") ?: signingConfigs.getByName("debug")
        }
    }
}

dependencies {
    implementation(project(":core:data"))
    implementation(project(":core:transfers"))
    implementation(project(":feature:clips"))
    implementation(project(":feature:files"))
    implementation(project(":feature:system"))
    implementation(project(":feature:appearance"))
    implementation(libs.coil.compose)
    implementation(libs.coil.network.okhttp)
    implementation(project(":core:designsystem"))
    implementation(project(":feature:pairing"))
    implementation(project(":feature:home"))
    implementation(project(":feature:settings"))
    implementation(libs.androidx.core.ktx)
    implementation(libs.androidx.activity.compose)
    implementation(libs.androidx.navigation.compose)
    implementation(libs.androidx.lifecycle.runtime.compose)
    implementation(libs.androidx.lifecycle.viewmodel.compose)
    implementation(libs.kotlinx.serialization.json)
}
