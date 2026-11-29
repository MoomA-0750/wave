package xyz.mooma0750.wave.ai

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.withTimeoutOrNull

/**
 * Claude が「いまの再生を置き換えて鳴らす」（play_songs）と言ったとき、実行前に利用者へ確かめる（Windows・Mac・iPhone と同じ）。
 * 画面は pending を見てダイアログを出し、答えを answer で返す。答えが来ない（画面を閉じた・会話を止めた）ときは断ったことにする。
 */
class ReplaceConfirmation(
    private val timeoutMs: Long = 120_000,
) {
    class Request(
        val count: Int,
    ) {
        internal val answer = CompletableDeferred<Boolean>()

        fun answer(replace: Boolean) {
            answer.complete(replace)
        }
    }

    private val mutablePending = MutableStateFlow<Request?>(null)
    val pending: StateFlow<Request?> = mutablePending.asStateFlow()

    /** 置き換えてよいか。断られた・答えが無かったときは false。 */
    suspend fun confirm(count: Int): Boolean {
        val request = Request(count)
        mutablePending.value = request
        try {
            return withTimeoutOrNull(timeoutMs) { request.answer.await() } ?: false
        } finally {
            if (mutablePending.value === request) mutablePending.value = null
        }
    }

    companion object {
        /** 断られたときに Claude へ返す文。 */
        const val DECLINED = "the user declined replacing the current playback. nothing was done; offer show_songs or add_to_queue instead"
    }
}
