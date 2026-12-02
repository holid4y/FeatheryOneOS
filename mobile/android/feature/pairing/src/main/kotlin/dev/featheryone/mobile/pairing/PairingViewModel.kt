package dev.featheryone.mobile.pairing

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dev.featheryone.mobile.data.PcRepository
import dev.featheryone.mobile.model.PcAddress
import dev.featheryone.mobile.network.LinkException
import java.net.UnknownHostException
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

data class PairingUiState(
    val address: String = "",
    val step: Step = Step.ADDRESS,
    val code: String = "",
    val busy: Boolean = false,
    val error: PairingError? = null,
    val secondsLeft: Int = 0,
    val retryIn: Int = 0,
) {
    enum class Step { ADDRESS, CODE }
}

sealed interface PairingError {
    data object InvalidAddress : PairingError
    data class Unreachable(val host: String) : PairingError
    data class NotTailnet(val host: String) : PairingError
    data class FromPc(val message: String) : PairingError
    data object Expired : PairingError
}

class PairingViewModel(
    private val repository: PcRepository,
    private val deviceName: String,
    private val ticker: suspend () -> Unit = { delay(1000) },
) : ViewModel() {
    private val _state = MutableStateFlow(PairingUiState())
    val state: StateFlow<PairingUiState> = _state.asStateFlow()
    private var countdown: Job? = null

    init {
        
        viewModelScope.launch {
            val last = repository.lastHost.first()
            if (last != null && _state.value.address.isEmpty()) {
                _state.update { it.copy(address = last) }
                connect()
            }
        }
    }

    fun onAddressChange(value: String) = _state.update { it.copy(address = value, error = null) }

    
    fun connect() {
        val address = PcAddress.parse(_state.value.address)
            ?: return _state.update { it.copy(error = PairingError.InvalidAddress) }
        if (_state.value.busy) return
        _state.update { it.copy(busy = true, error = null) }
        viewModelScope.launch {
            try {
                if (repository.autoPair(address, deviceName)) {
                    _state.update { it.copy(busy = false) }
                    return@launch
                }
                startCode(address)
            } catch (e: LinkException) {
                _state.update { it.copy(busy = false, error = e.toPairingError(address.host)) }
            }
        }
    }

    fun requestCode() {
        val address = PcAddress.parse(_state.value.address)
            ?: return _state.update { it.copy(error = PairingError.InvalidAddress) }
        _state.update { it.copy(busy = true, error = null) }
        viewModelScope.launch {
            try {
                startCode(address)
            } catch (e: LinkException) {
                _state.update { it.copy(busy = false, error = e.toPairingError(address.host)) }
            }
        }
    }

    private suspend fun startCode(address: PcAddress) {
        val expiresIn = repository.requestCode(address)
        _state.update { it.copy(busy = false, step = PairingUiState.Step.CODE, code = "") }
        startCountdown(expiresIn, retryIn = 30)
    }

    fun onCodeChange(value: String) {
        val digits = value.filter(Char::isDigit).take(6)
        _state.update { it.copy(code = digits, error = null) }
        if (digits.length == 6) confirm()
    }

    fun backToAddress() {
        countdown?.cancel()
        _state.update { it.copy(step = PairingUiState.Step.ADDRESS, code = "", error = null) }
    }

    private fun confirm() {
        val current = _state.value
        val address = PcAddress.parse(current.address) ?: return
        if (current.busy) return
        if (current.secondsLeft <= 0) return _state.update { it.copy(error = PairingError.Expired) }
        _state.update { it.copy(busy = true) }
        viewModelScope.launch {
            try {
                
                repository.confirm(address, current.code, deviceName)
                countdown?.cancel()
                _state.update { it.copy(busy = false) }
            } catch (e: LinkException) {
                _state.update { it.copy(busy = false, code = "", error = e.toPairingError(address.host)) }
            }
        }
    }

    private fun startCountdown(expiresIn: Int, retryIn: Int) {
        countdown?.cancel()
        _state.update { it.copy(secondsLeft = expiresIn, retryIn = retryIn) }
        countdown = viewModelScope.launch {
            while (_state.value.secondsLeft > 0 || _state.value.retryIn > 0) {
                ticker()
                _state.update {
                    it.copy(secondsLeft = (it.secondsLeft - 1).coerceAtLeast(0), retryIn = (it.retryIn - 1).coerceAtLeast(0))
                }
            }
        }
    }

    private fun LinkException.toPairingError(host: String): PairingError = when (this) {
        is LinkException.Unreachable ->
            if (cause is UnknownHostException && cause?.message?.contains("tailnet") == true) PairingError.NotTailnet(host)
            else PairingError.Unreachable(host)
        is LinkException.Api -> if (code == "expired") PairingError.Expired else PairingError.FromPc(message ?: "")
    }
}
