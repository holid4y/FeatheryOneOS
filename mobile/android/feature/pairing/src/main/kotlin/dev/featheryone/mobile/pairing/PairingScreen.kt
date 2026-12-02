package dev.featheryone.mobile.pairing

import androidx.compose.animation.AnimatedContent
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.featheryone.mobile.designsystem.Figures
import dev.featheryone.mobile.designsystem.Symbol
import dev.featheryone.mobile.designsystem.Symbols

@Composable
fun PairingScreen(viewModel: PairingViewModel) {
    val state by viewModel.state.collectAsStateWithLifecycle()
    Column(
        modifier = Modifier
            .fillMaxSize()
            .safeDrawingPadding()
            .imePadding()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 24.dp, vertical = 32.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        Symbol(Symbols.logo, contentDescription = null, modifier = Modifier.size(64.dp), tint = MaterialTheme.colorScheme.primary)
        Spacer(Modifier.height(8.dp))
        AnimatedContent(targetState = state.step, label = "pairing step") { step ->
            when (step) {
                PairingUiState.Step.ADDRESS -> AddressStep(state, viewModel)
                PairingUiState.Step.CODE -> CodeStep(state, viewModel)
            }
        }
    }
}

@Composable
private fun AddressStep(state: PairingUiState, viewModel: PairingViewModel) {
    Column(verticalArrangement = Arrangement.spacedBy(16.dp)) {
        Text(stringResource(R.string.pairing_title), style = MaterialTheme.typography.headlineMedium)
        Text(stringResource(R.string.pairing_intro), style = MaterialTheme.typography.bodyLarge,
            color = MaterialTheme.colorScheme.onSurfaceVariant)
        OutlinedTextField(
            value = state.address,
            onValueChange = viewModel::onAddressChange,
            label = { Text(stringResource(R.string.pairing_address_label)) },
            supportingText = { Text(errorText(state.error) ?: stringResource(R.string.pairing_address_help)) },
            isError = state.error != null,
            singleLine = true,
            enabled = !state.busy,
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Go, autoCorrectEnabled = false),
            keyboardActions = KeyboardActions(onGo = { viewModel.connect() }),
            modifier = Modifier.fillMaxWidth(),
        )
        Button(onClick = viewModel::connect, enabled = !state.busy && state.address.isNotBlank(),
            modifier = Modifier.fillMaxWidth().height(48.dp)) {
            if (state.busy) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
            else Text(stringResource(R.string.pairing_connect))
        }
        Text(stringResource(R.string.pairing_auto_help), style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
private fun CodeStep(state: PairingUiState, viewModel: PairingViewModel) {
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    val host = state.address.trim().substringBefore('.')
    Column(verticalArrangement = Arrangement.spacedBy(16.dp)) {
        Text(stringResource(R.string.pairing_code_title), style = MaterialTheme.typography.headlineMedium)
        Text(stringResource(R.string.pairing_code_intro, host), style = MaterialTheme.typography.bodyLarge,
            color = MaterialTheme.colorScheme.onSurfaceVariant)
        OutlinedTextField(
            value = state.code,
            onValueChange = viewModel::onCodeChange,
            label = { Text(stringResource(R.string.pairing_code_label)) },
            textStyle = Figures.large,
            supportingText = {
                Text(errorText(state.error) ?: if (state.secondsLeft > 0)
                    stringResource(R.string.pairing_code_expires, state.secondsLeft / 60, state.secondsLeft % 60)
                else stringResource(R.string.pairing_code_expired))
            },
            isError = state.error != null || state.secondsLeft == 0,
            singleLine = true,
            enabled = !state.busy,
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.NumberPassword, imeAction = ImeAction.Done),
            modifier = Modifier.fillMaxWidth().focusRequester(focus),
        )
        TextButton(onClick = viewModel::requestCode, enabled = state.retryIn == 0 && !state.busy) {
            Text(if (state.retryIn > 0) stringResource(R.string.pairing_again_wait, state.retryIn)
                 else stringResource(R.string.pairing_again))
        }
        TextButton(onClick = viewModel::backToAddress, enabled = !state.busy) {
            Text(stringResource(R.string.pairing_change_address))
        }
    }
}

@Composable
private fun errorText(error: PairingError?): String? = when (error) {
    null -> null
    PairingError.InvalidAddress -> stringResource(R.string.pairing_address_invalid)
    is PairingError.Unreachable -> stringResource(R.string.pairing_unreachable, error.host)
    is PairingError.NotTailnet -> stringResource(R.string.pairing_not_tailnet, error.host)
    is PairingError.FromPc -> error.message
    PairingError.Expired -> stringResource(R.string.pairing_code_expired)
}
