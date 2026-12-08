plugins {
    id("com.android.application")
}

val keystoreFile = rootProject.file("keystore/painel.jks")

// The signing key lives inside the project (ignored by git) and is only generated if missing.
val createKey = tasks.register<Exec>("createKey") {
    onlyIf { !keystoreFile.exists() }
    doFirst { keystoreFile.parentFile.mkdirs() }
    commandLine(
        "keytool", "-genkeypair", "-keystore", keystoreFile.absolutePath,
        "-storepass", "painel-debug", "-keypass", "painel-debug",
        "-alias", "painel", "-keyalg", "RSA", "-keysize", "2048", "-validity", "10000",
        "-dname", "CN=Panel"
    )
}

android {
    namespace = "one.feathery.panel"
    compileSdk = 37
    compileSdkMinor = 2

    defaultConfig {
        applicationId = "one.feathery.panel"
        minSdk = 22
        // Fire OS 5 has no runtime permissions.
        targetSdk = 22
        versionCode = 1
        versionName = "0.1.0"
    }

    // AGP 9 pulls in the Kotlin stdlib on its own; the app is Java only and R8 strips its code.
    // Only its metadata files are left, which are useless in the APK.
    packaging {
        resources {
            excludes += "kotlin/**"
        }
    }

    lint {
        // Fire OS 5 deliberately stays on an old targetSdk (no runtime permissions).
        disable += "ExpiredTargetSdkVersion"
        // Single-language app, with screens built in code (never inflated from XML).
        disable += "SetTextI18n"
        disable += "ViewConstructor"
    }

    signingConfigs {
        create("panel") {
            storeFile = keystoreFile
            storePassword = "painel-debug"
            keyAlias = "painel"
            keyPassword = "painel-debug"
        }
    }

    buildTypes {
        debug {
            signingConfig = signingConfigs.getByName("panel")
        }
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"))
            signingConfig = signingConfigs.getByName("panel")
        }
    }

    // Bytecode 11 (javac 25 warns about anything lower).
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_11
        targetCompatibility = JavaVersion.VERSION_11
    }
}

// String concatenation without invokedynamic: older d8 versions trip over it.
tasks.withType<JavaCompile>().configureEach {
    options.compilerArgs.add("-XDstringConcat=inline")
}

tasks.matching { it.name == "preBuild" }.configureEach { dependsOn(createKey) }

dependencies {
    testImplementation("junit:junit:4.13.2")
    // Copy of Android's org.json (Apache 2.0), for JVM unit tests only.
    testImplementation("com.vaadin.external.google:android-json:0.0.20131108.vaadin1")
}
