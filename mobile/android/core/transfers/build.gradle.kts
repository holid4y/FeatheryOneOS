plugins {
    id("featheryone.android.library")
}

android {
    namespace = "dev.featheryone.mobile.transfers"
}

dependencies {
    api(project(":core:data"))
    api(libs.work.runtime.ktx)
    implementation(libs.androidx.core.ktx)
    implementation(libs.kotlinx.coroutines.android)
    testImplementation(libs.kotlin.test)
    testImplementation(libs.junit)
}
