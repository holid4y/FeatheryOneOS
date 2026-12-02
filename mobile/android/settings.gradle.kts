pluginManagement {
    includeBuild("build-logic")
    repositories {
        google()
        mavenCentral()
        gradlePluginPortal()
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        google()
        mavenCentral()
    }
}

rootProject.name = "featheryone-mobile"
include(":app")
include(":core:model", ":core:network", ":core:data", ":core:designsystem", ":core:media", ":core:transfers")
include(":feature:pairing", ":feature:home", ":feature:settings", ":feature:clips", ":feature:files", ":feature:system", ":feature:appearance")
