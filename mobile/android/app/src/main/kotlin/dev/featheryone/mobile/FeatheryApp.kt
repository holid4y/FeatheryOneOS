package dev.featheryone.mobile

import android.Manifest
import android.content.pm.PackageManager
import android.os.Build
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.EnterTransition
import androidx.compose.animation.ExitTransition
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.slideOutVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.core.content.ContextCompat
import androidx.lifecycle.viewmodel.compose.viewModel
import androidx.navigation.NavDestination.Companion.hasRoute
import androidx.navigation.NavGraph.Companion.findStartDestination
import androidx.navigation.compose.NavHost
import androidx.navigation.compose.composable
import androidx.navigation.compose.currentBackStackEntryAsState
import androidx.navigation.compose.rememberNavController
import androidx.navigation.toRoute
import dev.featheryone.mobile.appearance.AppearanceScreen
import dev.featheryone.mobile.appearance.AppearanceViewModel
import dev.featheryone.mobile.clips.ClipEditorScreen
import dev.featheryone.mobile.clips.ClipEditorViewModel
import dev.featheryone.mobile.clips.ClipPlayerScreen
import dev.featheryone.mobile.clips.ClipPlayerViewModel
import dev.featheryone.mobile.clips.ClipsScreen
import dev.featheryone.mobile.clips.ClipsViewModel
import dev.featheryone.mobile.data.AppPreferences
import dev.featheryone.mobile.data.PcLibrary
import dev.featheryone.mobile.data.PcRepository
import dev.featheryone.mobile.data.PcSession
import dev.featheryone.mobile.designsystem.FeatheryTheme
import dev.featheryone.mobile.designsystem.LocalReducedMotion
import dev.featheryone.mobile.designsystem.Motion
import dev.featheryone.mobile.designsystem.PcPalette
import dev.featheryone.mobile.designsystem.Symbol
import dev.featheryone.mobile.designsystem.Symbols
import dev.featheryone.mobile.designsystem.rememberReducedMotion
import dev.featheryone.mobile.files.FileViewPrefs
import dev.featheryone.mobile.files.FilesScreen
import dev.featheryone.mobile.files.FilesViewModel
import dev.featheryone.mobile.files.TransfersScreen
import dev.featheryone.mobile.home.HomeScreen
import dev.featheryone.mobile.home.HomeViewModel
import dev.featheryone.mobile.model.ThemeState
import dev.featheryone.mobile.pairing.PairingScreen
import dev.featheryone.mobile.pairing.PairingViewModel
import dev.featheryone.mobile.settings.LicensesScreen
import dev.featheryone.mobile.settings.SettingsScreen
import dev.featheryone.mobile.settings.SettingsViewModel
import dev.featheryone.mobile.system.SystemScreen
import dev.featheryone.mobile.system.SystemViewModel
import dev.featheryone.mobile.transfers.TransferInfo
import dev.featheryone.mobile.transfers.TransferQueue
import kotlinx.serialization.Serializable
import okhttp3.OkHttpClient

@Serializable object HomeRoute
@Serializable object ClipsRoute
@Serializable data class ClipRoute(val id: String)
@Serializable data class ClipEditRoute(val id: String)
@Serializable object FilesRoute
@Serializable object TransfersRoute
@Serializable object SystemRoute
@Serializable object AppearanceRoute
@Serializable object SettingsRoute
@Serializable object LicensesRoute

class AppDeps(
    val repository: PcRepository,
    val library: PcLibrary,
    val transfers: TransferQueue,
    val mediaClient: OkHttpClient,
    val fileView: FileViewPrefs,
)

private class Tab(val route: Any, val icon: Int, val label: Int)

private val tabs = listOf(
    Tab(HomeRoute, Symbols.home, R.string.nav_home),
    Tab(ClipsRoute, Symbols.clips, R.string.nav_clips),
    Tab(FilesRoute, Symbols.folder, R.string.nav_files),
    Tab(SystemRoute, Symbols.system, R.string.nav_system),
)

private object Unknown

@Composable
fun FeatheryApp(deps: AppDeps, deviceName: String, version: String) {
    val repository = deps.repository
    val pc by repository.pc.collectAsState(initial = Unknown)
    val preferences by repository.preferences.collectAsState(initial = AppPreferences())
    val theme by repository.palette.collectAsState(initial = null)
    val palette = paletteFor(preferences, theme)
    CompositionLocalProvider(LocalReducedMotion provides rememberReducedMotion()) {
        FeatheryTheme(palette) {
            Surface(Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.surface) {
                AnimatedContent(
                    targetState = pc,
                    contentKey = { if (it is PcSession) "paired" else it?.javaClass?.simpleName ?: "none" },
                    transitionSpec = { fadeIn(Motion.enter(90)) togetherWith fadeOut(Motion.exit()) },
                    label = "paired or not",
                ) { state ->
                    when (state) {
                        Unknown -> Unit
                        is PcSession -> MainShell(deps, version)
                        else -> PairingScreen(viewModel { PairingViewModel(repository, deviceName) })
                    }
                }
            }
        }
    }
}

private fun paletteFor(preferences: AppPreferences, theme: ThemeState?): PcPalette? {
    if (!preferences.followPcColours || theme == null || theme.colours.isEmpty()) return null
    return PcPalette(theme.colours, dark = theme.mode == "dark")
}

@Composable
private fun MainShell(deps: AppDeps, version: String) {
    val nav = rememberNavController()
    val snackbar = remember { SnackbarHostState() }
    val entry by nav.currentBackStackEntryAsState()
    val destination = entry?.destination
    val atTop = destination == null || tabs.any { destination.hasRoute(it.route::class) }
    AskNotificationsWhenTransferring(deps.transfers)
    Scaffold(
        contentWindowInsets = WindowInsets(0, 0, 0, 0),
        snackbarHost = { SnackbarHost(snackbar, Modifier.navigationBarsPadding()) },
        bottomBar = {
            AnimatedVisibility(visible = atTop, enter = slideInVertically(Motion.enter()) { it }, exit = slideOutVertically(Motion.exit()) { it }) {
                NavigationBar {
                    tabs.forEach { tab ->
                        NavigationBarItem(
                            selected = destination?.hasRoute(tab.route::class) ?: (tab.route == HomeRoute),
                            onClick = {
                                nav.navigate(tab.route) {
                                    popUpTo(nav.graph.findStartDestination().id) { saveState = true }
                                    launchSingleTop = true
                                    restoreState = true
                                }
                            },
                            icon = { Symbol(tab.icon, contentDescription = null) },
                            label = { Text(stringResource(tab.label)) },
                        )
                    }
                }
            }
        },
    ) { padding ->
        NavHost(
            navController = nav,
            startDestination = HomeRoute,
            modifier = Modifier.padding(padding),
            enterTransition = { slideIn() },
            exitTransition = { fadeOut(tween(90, easing = Motion.EaseOut)) },
            popEnterTransition = { fadeIn(tween(210, delayMillis = 90, easing = Motion.EaseOut)) },
            popExitTransition = { slideOut() },
        ) {
            val settings = { nav.navigate(SettingsRoute) }
            val transfers = { nav.navigate(TransfersRoute) }
            composable<HomeRoute>(enterTransition = { fadeThrough() }, popEnterTransition = { fadeThrough() }) {
                HomeScreen(viewModel { HomeViewModel(deps.repository) }, snackbar, onSettings = settings,
                    onAppearance = { nav.navigate(AppearanceRoute) })
            }
            composable<ClipsRoute>(enterTransition = { fadeThrough() }, popEnterTransition = { fadeThrough() }) { backStack ->
                val model = viewModel { ClipsViewModel(deps.library) }
                
                val removed by backStack.savedStateHandle.getStateFlow<String?>("removed", null).collectAsState()
                LaunchedEffect(removed) {
                    removed?.let { model.removed(it); backStack.savedStateHandle["removed"] = null }
                }
                
                val edited by backStack.savedStateHandle.getStateFlow("edited", false).collectAsState()
                LaunchedEffect(edited) {
                    if (edited) { model.refresh(); backStack.savedStateHandle["edited"] = false }
                }
                ClipsScreen(model, onOpen = { nav.navigate(ClipRoute(it.id)) }, onTransfers = transfers, onSettings = settings)
            }
            composable<ClipRoute> { backStack ->
                val id = backStack.toRoute<ClipRoute>().id
                ClipPlayerScreen(
                    viewModel { ClipPlayerViewModel(id, deps.library, deps.transfers) }, deps.mediaClient, snackbar,
                    onBack = { nav.popBackStack() },
                    onGone = {
                        nav.previousBackStackEntry?.savedStateHandle?.set("removed", id)
                        nav.popBackStack()
                    },
                    onEdit = { nav.navigate(ClipEditRoute(id)) },
                )
            }
            composable<ClipEditRoute> { backStack ->
                val id = backStack.toRoute<ClipEditRoute>().id
                ClipEditorScreen(
                    viewModel { ClipEditorViewModel(id, deps.library) }, deps.mediaClient, snackbar,
                    onBack = { nav.popBackStack() },
                    onOpen = { newId ->
                        try {
                            nav.getBackStackEntry<ClipsRoute>().savedStateHandle["edited"] = true
                        } catch (e: IllegalArgumentException) {
                            
                        }
                        nav.navigate(ClipRoute(newId)) { popUpTo<ClipEditRoute> { inclusive = true } }
                    },
                )
            }
            composable<FilesRoute>(enterTransition = { fadeThrough() }, popEnterTransition = { fadeThrough() }) {
                FilesScreen(viewModel { FilesViewModel(deps.library, deps.transfers, deps.fileView) }, deps.mediaClient, snackbar,
                    onTransfers = transfers, onSettings = settings)
            }
            composable<SystemRoute>(enterTransition = { fadeThrough() }, popEnterTransition = { fadeThrough() }) {
                SystemScreen(viewModel { SystemViewModel(deps.library) }, snackbar, onSettings = settings)
            }
            composable<TransfersRoute> { TransfersScreen(deps.transfers, onBack = { nav.popBackStack() }) }
            composable<AppearanceRoute> {
                AppearanceScreen(viewModel { AppearanceViewModel(deps.repository, deps.library) }, snackbar,
                    onBack = { nav.popBackStack() })
            }
            composable<SettingsRoute> {
                SettingsScreen(viewModel { SettingsViewModel(deps.repository) }, version,
                    onLicenses = { nav.navigate(LicensesRoute) }, onBack = { nav.popBackStack() })
            }
            composable<LicensesRoute> { LicensesScreen(onBack = { nav.popBackStack() }) }
        }
    }
}

@Composable
private fun AskNotificationsWhenTransferring(transfers: TransferQueue) {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return
    val context = LocalContext.current
    val list by transfers.all.collectAsState(initial = emptyList())
    val active = list.any { it.state == TransferInfo.State.RUNNING || it.state == TransferInfo.State.WAITING }
    var asked by rememberSaveable { mutableStateOf(false) }
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { }
    LaunchedEffect(active) {
        val granted = ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED
        if (active && !asked && !granted) {
            asked = true
            launcher.launch(Manifest.permission.POST_NOTIFICATIONS)
        }
    }
}

private fun fadeThrough(): EnterTransition =
    fadeIn(tween(210, delayMillis = 90, easing = Motion.EaseOut)) + scaleIn(tween(210, 90, Motion.EaseOut), initialScale = 0.96f)

private fun slideIn(): EnterTransition =
    slideInHorizontally(Motion.enter()) { it / 10 } + fadeIn(Motion.enter())

private fun slideOut(): ExitTransition =
    slideOutHorizontally(Motion.exit()) { it / 10 } + fadeOut(Motion.exit())
