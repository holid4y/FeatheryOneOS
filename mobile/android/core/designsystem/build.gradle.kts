plugins {
    id("featheryone.android.library")
    id("featheryone.android.compose")
}

android {
    namespace = "dev.featheryone.mobile.designsystem"
}

dependencies {
    implementation(libs.androidx.core.ktx)
}
