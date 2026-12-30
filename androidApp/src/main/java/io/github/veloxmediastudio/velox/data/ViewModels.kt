package io.github.veloxmediastudio.velox.data

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

sealed interface LoadUiState<out T> {
    data object Loading : LoadUiState<Nothing>
    data class Success<T>(val detail: T) : LoadUiState<T>
    data object Error : LoadUiState<Nothing>
}

class LoadViewModel<T>(
    private val fetch: suspend () -> T,
) : ViewModel() {
    private val _state = MutableStateFlow<LoadUiState<T>>(LoadUiState.Loading)
    val state: StateFlow<LoadUiState<T>> = _state.asStateFlow()

    private val _saving = MutableStateFlow(false)
    val saving: StateFlow<Boolean> = _saving.asStateFlow()

    private var loadJob: Job? = null
    private var refreshJob: Job? = null
    private var saveJob: Job? = null
    private var pendingRefresh = false

    init { load() }

    fun retry() = load()

    fun refreshSilently() {
        if (_state.value !is LoadUiState.Success) return
        if (_saving.value) {
            pendingRefresh = true
            return
        }
        refreshJob?.cancel()
        refreshJob = viewModelScope.launch {
            try {
                _state.value = LoadUiState.Success(fetch())
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                // Keep the content already on screen.
            }
        }
    }

    fun save(action: suspend () -> T, onError: () -> Unit) {
        if (_saving.value) return
        _saving.value = true
        pendingRefresh = false
        refreshJob?.cancel()
        refreshJob = null
        saveJob?.cancel()
        saveJob = viewModelScope.launch {
            try {
                _state.value = LoadUiState.Success(action())
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                onError()
            } finally {
                _saving.value = false
                if (pendingRefresh) {
                    pendingRefresh = false
                    refreshSilently()
                }
            }
        }
    }

    private fun load() {
        loadJob?.cancel()
        refreshJob?.cancel()
        _state.value = LoadUiState.Loading
        loadJob = viewModelScope.launch {
            _state.value = try {
                LoadUiState.Success(fetch())
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                LoadUiState.Error
            }
        }
    }
}
