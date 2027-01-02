plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("com.facebook.react")
}

react { autolinkLibrariesWithApp() }

// React Native 默认从打包输入中排除了 node_modules，依赖升级也要重新运行 Metro。
tasks.withType<com.facebook.react.tasks.BundleHermesCTask>().configureEach {
    inputs.files(rootDir.resolve("../package.json"), rootDir.resolve("../package-lock.json"))
}

val workspace = rootDir.resolve("../..")
val coreVersion = workspace.resolve("Cargo.toml").readLines()
    .first { it.startsWith("version = ") }.substringAfter('"').substringBefore('"')

android {
    namespace = "net.ice3tier.mobile"
    compileSdk = 36
    defaultConfig {
        applicationId = "net.ice3tier.mobile"
        minSdk = 26
        targetSdk = 36
        versionCode = 4
        versionName = coreVersion
        ndk { abiFilters += "arm64-v8a" }
    }
    ndkVersion = rootProject.extra["ndkVersion"] as String
    buildTypes {
        create("preview") {
            initWith(getByName("release"))
            signingConfig = signingConfigs.getByName("debug")
            matchingFallbacks += "release"
            versionNameSuffix = "-preview"
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    sourceSets.getByName("main").jniLibs.srcDir(layout.buildDirectory.dir("native/jniLibs"))
}

val buildCore by tasks.registering(Exec::class) {
    workingDir(workspace)
    commandLine("bash", "mobile/android/build-core.sh")
    environment("ANDROID_HOME", android.sdkDirectory)
    inputs.files(workspace.resolve("Cargo.lock"), workspace.resolve("Cargo.toml"), rootDir.resolve("build-core.sh"))
    inputs.files(fileTree(workspace.resolve("crates")) { include("**/*.rs", "**/*.toml", "**/*.ftl") })
    inputs.dir(workspace.resolve("mobile/core"))
    outputs.dir(layout.buildDirectory.dir("native"))
}
tasks.named("preBuild") { dependsOn(buildCore) }

dependencies {
    testImplementation("junit:junit:4.13.2")
    implementation(files(layout.buildDirectory.file("native/verifier.aar")).builtBy(buildCore))
    implementation("com.facebook.react:react-android")
    implementation("com.facebook.react:hermes-android")
    implementation("androidx.appcompat:appcompat:1.7.1")
    implementation("androidx.core:core-ktx:1.17.0")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.9.0")
}
