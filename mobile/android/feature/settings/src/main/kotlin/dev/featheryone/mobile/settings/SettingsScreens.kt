@file:OptIn(ExperimentalMaterial3Api::class)

package dev.featheryone.mobile.settings

import androidx.compose.animation.AnimatedContent
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.featheryone.mobile.data.QuickControl
import dev.featheryone.mobile.designsystem.Symbol
import dev.featheryone.mobile.designsystem.Symbols

@Composable
private fun Entry(icon: Int, title: String, detail: String, onClick: () -> Unit) {
    ListItem(
        headlineContent = { Text(title) },
        supportingContent = { Text(detail) },
        leadingContent = { Symbol(icon, contentDescription = null) },
        colors = ListItemDefaults.colors(containerColor = Color.Transparent),
        modifier = Modifier.clickable(onClick = onClick),
    )
}

@Composable
fun SettingsScreen(viewModel: SettingsViewModel, versionName: String, onLicenses: () -> Unit, onBack: () -> Unit) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    Column(Modifier.fillMaxSize()) {
        TopAppBar(
            title = { Text(stringResource(R.string.settings_title)) },
            navigationIcon = { IconButton(onClick = onBack) { Symbol(Symbols.back, stringResource(R.string.settings_back)) } },
        )
        Column(Modifier.verticalScroll(rememberScrollState()).navigationBarsPadding().padding(bottom = 24.dp)) {
            Section(stringResource(R.string.settings_pc))
            ListItem(
                headlineContent = { Text(state.pcName) },
                supportingContent = { Text(state.host) },
                leadingContent = { Symbol(Symbols.desktop, contentDescription = null) },
                colors = ListItemDefaults.colors(containerColor = Color.Transparent),
            )
            ListItem(
                headlineContent = { Text(stringResource(R.string.settings_test)) },
                supportingContent = {
                    AnimatedContent(targetState = state.ping, label = "test result") { ping ->
                        when (ping) {
                            null -> Text(" ")
                            PingResult.Running -> CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
                            is PingResult.Answered -> Text(stringResource(R.string.settings_test_ok, ping.latencyMs))
                            PingResult.Failed -> Text(stringResource(R.string.settings_test_fail), color = MaterialTheme.colorScheme.error)
                        }
                    }
                },
                leadingContent = { Symbol(Symbols.network, contentDescription = null) },
                colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                modifier = Modifier.clickable(onClick = viewModel::testConnection),
            )

            Section(stringResource(R.string.settings_home))
            listOf(
                QuickControl.REPLAY to R.string.settings_control_replay,
                QuickControl.MIC to R.string.settings_control_mic,
                QuickControl.LOCK to R.string.settings_control_lock,
                QuickControl.THEME to R.string.settings_control_theme,
                QuickControl.WALLPAPER to R.string.settings_control_wallpaper,
                QuickControl.VOLUME to R.string.settings_control_volume,
                QuickControl.POWER to R.string.settings_control_power,
            ).forEach { (control, label) ->
                val on = control in state.preferences.quickControls
                SwitchRow(stringResource(label), null, on) { viewModel.setControl(control, it) }
            }

            Section(stringResource(R.string.settings_look))
            SwitchRow(stringResource(R.string.settings_follow_pc), stringResource(R.string.settings_follow_pc_detail),
                state.preferences.followPcColours, viewModel::setFollowPcColours)

            Section(stringResource(R.string.settings_about))
            Entry(Symbols.info, stringResource(R.string.settings_licenses), stringResource(R.string.settings_licenses_detail), onLicenses)

            HorizontalDivider(Modifier.padding(vertical = 16.dp))
            ListItem(
                headlineContent = { Text(stringResource(R.string.settings_unpair), color = MaterialTheme.colorScheme.error) },
                supportingContent = { Text(stringResource(R.string.settings_unpair_detail)) },
                leadingContent = { Symbol(Symbols.unlink, contentDescription = null, tint = MaterialTheme.colorScheme.error) },
                colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                modifier = Modifier.clickable(onClick = viewModel::askUnpair),
            )
            Text(stringResource(R.string.settings_version, versionName), style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp))
        }
    }
    if (state.confirmUnpair) {
        AlertDialog(
            onDismissRequest = viewModel::cancelUnpair,
            icon = { Symbol(Symbols.unlink, contentDescription = null) },
            title = { Text(stringResource(R.string.settings_unpair_question, state.pcName)) },
            text = { Text(stringResource(R.string.settings_unpair_detail)) },
            confirmButton = {
                TextButton(onClick = viewModel::unpair) {
                    Text(stringResource(R.string.settings_unpair_confirm), color = MaterialTheme.colorScheme.error)
                }
            },
            dismissButton = { TextButton(onClick = viewModel::cancelUnpair) { Text(stringResource(R.string.settings_cancel)) } },
        )
    }
}

@Composable
private fun Section(title: String) {
    Text(title, style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.primary,
        modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 24.dp, bottom = 4.dp))
}

@Composable
private fun SwitchRow(title: String, detail: String?, checked: Boolean, onChange: (Boolean) -> Unit) {
    ListItem(
        headlineContent = { Text(title) },
        supportingContent = detail?.let { { Text(it) } },
        trailingContent = { Switch(checked = checked, onCheckedChange = null) },
        colors = ListItemDefaults.colors(containerColor = Color.Transparent),
        modifier = Modifier.clickable { onChange(!checked) },
    )
}

@Composable
fun LicensesScreen(onBack: () -> Unit) {
    val context = LocalContext.current
    Column(Modifier.fillMaxSize()) {
        TopAppBar(
            title = { Text(stringResource(R.string.licenses_title)) },
            navigationIcon = { IconButton(onClick = onBack) { Symbol(Symbols.back, stringResource(R.string.settings_back)) } },
        )
        Column(Modifier.verticalScroll(rememberScrollState()).navigationBarsPadding().padding(bottom = 24.dp)) {
            listOf(
                Triple(R.string.licenses_rubik, R.string.licenses_rubik_detail, "licenses/rubik-ofl.txt"),
                Triple(R.string.licenses_symbols, R.string.licenses_symbols_detail, "licenses/material-symbols-apache-2.0.txt"),
            ).forEach { (title, detail, file) ->
                var open by remember { mutableStateOf(false) }
                ListItem(
                    headlineContent = { Text(stringResource(title)) },
                    supportingContent = { Text(stringResource(detail)) },
                    colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                    modifier = Modifier.clickable { open = !open },
                )
                if (open) {
                    val text = remember(file) { context.assets.open(file).bufferedReader().use { it.readText() } }
                    Text(text, style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(horizontal = 16.dp))
                    Spacer(Modifier.height(16.dp))
                }
            }
        }
    }
}
