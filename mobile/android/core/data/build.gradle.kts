plugins {
    id("featheryone.android.library")
}

android {
    namespace = "dev.featheryone.mobile.data"
}

dependencies {
    api(project(":core:network"))
    implementation(libs.androidx.datastore.preferences)
    implementation(libs.kotlinx.coroutines.android)
    testImplementation(libs.kotlin.test)
    testImplementation(libs.junit)
}
