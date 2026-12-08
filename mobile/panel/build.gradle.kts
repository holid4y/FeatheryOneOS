plugins {
    id("com.android.application") version "9.4.1" apply false
}

// Build output goes outside the project (/tmp is a small tmpfs).
allprojects {
    layout.buildDirectory.set(
        file("${System.getProperty("user.home")}/.cache/featheryone-build/panel-app/${project.name}")
    )
}
