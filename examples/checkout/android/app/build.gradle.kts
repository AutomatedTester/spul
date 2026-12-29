plugins {
    id("com.android.application") version "8.9.1"
    id("org.jetbrains.kotlin.android") version "2.1.20"
    id("org.jetbrains.kotlin.plugin.compose") version "2.1.20"
}

android {
    namespace = "dev.spul.checkout"
    compileSdk = 36
    defaultConfig {
        applicationId = "dev.spul.checkout"
        minSdk = 30
        targetSdk = 36
        versionCode = 1
        versionName = "0.1.0"
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        // Where the cart service is. 10.0.2.2 is the emulator's name for the
        // machine it runs on.
        val shop = providers.gradleProperty("shop").getOrElse("http://10.0.2.2:4001")
        buildConfigField("String", "SHOP", "\"$shop\"")
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions { jvmTarget = "17" }
    buildFeatures {
        compose = true
        buildConfig = true
    }
    testOptions { unitTests.isIncludeAndroidResources = true }
    // The same tests run here, in Robolectric, and on a device. The web
    // client's tapes answer both.
    for (name in listOf("test", "androidTest")) {
        sourceSets[name].java.srcDir("src/sharedTest/java")
        sourceSets[name].resources.srcDir("../../tapes")
    }
}

dependencies {
    implementation(platform("androidx.compose:compose-bom:2025.04.00"))
    implementation("androidx.compose.material3:material3")
    implementation("androidx.activity:activity-compose:1.10.1")
    implementation("androidx.lifecycle:lifecycle-viewmodel-compose:2.8.7")
    implementation("com.squareup.okhttp3:okhttp:4.12.0")
    debugImplementation("androidx.compose.ui:ui-test-manifest")
    for (tests in listOf("testImplementation", "androidTestImplementation")) {
        tests(platform("androidx.compose:compose-bom:2025.04.00"))
        tests("androidx.compose.ui:ui-test-junit4")
        tests("androidx.test:core-ktx:1.6.1")
        tests("androidx.test.ext:junit:1.2.1")
        tests("androidx.test.espresso:espresso-core:3.6.1")
        tests("com.squareup.okhttp3:mockwebserver:4.12.0")
    }
    testImplementation("org.robolectric:robolectric:4.15.1")
    androidTestImplementation("androidx.test:runner:1.6.2")
    androidTestImplementation("androidx.test.espresso:espresso-web:3.6.1")
}
