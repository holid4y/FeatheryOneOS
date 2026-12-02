package dev.featheryone.mobile.designsystem

import androidx.compose.material3.Typography
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp

val Rubik = FontFamily(
    Font(R.font.rubik_regular, FontWeight.Normal),
    Font(R.font.rubik_medium, FontWeight.Medium),
)

private val base = Typography()

val FeatheryTypography = Typography(
    displayLarge = base.displayLarge.copy(fontFamily = Rubik, fontWeight = FontWeight.Medium),
    displayMedium = base.displayMedium.copy(fontFamily = Rubik, fontWeight = FontWeight.Medium),
    displaySmall = base.displaySmall.copy(fontFamily = Rubik, fontWeight = FontWeight.Medium),
    headlineLarge = base.headlineLarge.copy(fontFamily = Rubik, fontWeight = FontWeight.Medium, letterSpacing = (-0.01).em),
    headlineMedium = base.headlineMedium.copy(fontFamily = Rubik, fontWeight = FontWeight.Medium, letterSpacing = (-0.01).em),
    headlineSmall = base.headlineSmall.copy(fontFamily = Rubik, fontWeight = FontWeight.Medium),
    titleLarge = base.titleLarge.copy(fontFamily = Rubik, fontWeight = FontWeight.Medium),
    titleMedium = base.titleMedium,
    titleSmall = base.titleSmall,
    bodyLarge = base.bodyLarge,
    bodyMedium = base.bodyMedium,
    bodySmall = base.bodySmall,
    labelLarge = base.labelLarge,
    labelMedium = base.labelMedium,
    labelSmall = base.labelSmall,
)

object Figures {
    val large = TextStyle(fontFamily = Rubik, fontWeight = FontWeight.Medium, fontSize = 32.sp, lineHeight = 36.sp,
        fontFeatureSettings = "tnum", letterSpacing = (-0.01).em)
    val medium = TextStyle(fontFamily = Rubik, fontWeight = FontWeight.Medium, fontSize = 24.sp, lineHeight = 28.sp,
        fontFeatureSettings = "tnum")
    val small = TextStyle(fontFamily = Rubik, fontWeight = FontWeight.Normal, fontSize = 16.sp, lineHeight = 20.sp,
        fontFeatureSettings = "tnum")
}
