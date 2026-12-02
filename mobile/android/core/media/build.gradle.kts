plugins {
    id("featheryone.android.library")
    id("featheryone.android.compose")
}

android {
    namespace = "dev.featheryone.mobile.media"
}

dependencies {
    implementation(project(":core:designsystem"))
    api(libs.media3.exoplayer)
    implementation(libs.media3.datasource.okhttp)
    implementation(libs.media3.ui.compose)
    implementation(libs.okhttp)
    implementation(libs.androidx.lifecycle.runtime.compose)
}
