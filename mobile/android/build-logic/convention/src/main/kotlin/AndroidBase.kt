import com.android.build.api.dsl.CommonExtension
import org.gradle.api.JavaVersion

internal fun CommonExtension.featheryoneDefaults() {
    compileSdk = 37
    compileSdkMinor = 2
    defaultConfig.minSdk = 29
    compileOptions.sourceCompatibility = JavaVersion.VERSION_17
    compileOptions.targetCompatibility = JavaVersion.VERSION_17
}
