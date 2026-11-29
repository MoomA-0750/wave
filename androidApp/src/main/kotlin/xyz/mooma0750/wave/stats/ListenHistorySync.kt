package xyz.mooma0750.wave.stats

import android.util.Log
import java.util.TimeZone
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import xyz.mooma0750.wave.WaveApplication
import xyz.mooma0750.wave.core.auth.AuthManager
import xyz.mooma0750.wave.core.auth.AuthState
import xyz.mooma0750.wave.core.music.HistorySection
import xyz.mooma0750.wave.core.music.MusicRepository
import xyz.mooma0750.wave.core.session.CallResult
import xyz.mooma0750.wave.core.stats.HistoryImport
import xyz.mooma0750.wave.core.stats.Zone
import xyz.mooma0750.wave.settings.AppSettings

/** 端末の時間帯（stats の Zone）。 */
fun localZone(): Zone = Zone { TimeZone.getDefault().getOffset(it).toLong() }

/**
 * YouTube Music の再生履歴（全端末ぶん）を聴取ログへ取り込む（Windows の ListenHistorySync と同じ）。
 * 開いたときだけでなく、起動後 20 秒と 3 時間おきに裏で取り込んで、取りこぼしを減らす（ログに残したものは消えない）。
 */
class ListenHistorySync(
    private val music: MusicRepository,
    private val auth: AuthManager,
    private val store: ListenStore,
    private val settings: AppSettings,
) {
    private val running = AtomicBoolean(false)

    /** 取り込んだ件数。ログイン前・切ってあるとき・別の取り込み中は 0。 */
    suspend fun run(): Int {
        if (!settings.isRecordListensEnabled() || auth.state.value !is AuthState.LoggedIn) return 0
        if (!running.compareAndSet(false, true)) return 0
        try {
            // 続きがあれば尽きるまで読む。区切りは同じ題が次のページにも続くので、全部集めてから 1 回で変換する
            val sections = mutableListOf<HistorySection>()
            var token: String? = null
            for (page in 0 until MAX_PAGES) {
                val result = music.history(token) as? CallResult.Ok ?: break
                sections += result.value.sections
                val next = result.value.continuation
                if (next == null || next == token) break
                token = next
            }
            if (sections.isEmpty()) return 0
            val entries = HistoryImport.toEntries(sections, System.currentTimeMillis(), localZone(), store.entries())
            val added = store.import(entries)
            Log.i(WaveApplication.LOG_TAG, "stats history sections=${sections.size} songs=${sections.sumOf { it.songs.size }} added=$added")
            return added
        } finally {
            running.set(false)
        }
    }

    /** 起動後に 1 回、そのあと数時間おきに取り込む。ログインするまでは待つ。 */
    suspend fun loop() {
        while (true) {
            delay(20_000)
            try {
                run()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                Log.w(WaveApplication.LOG_TAG, "stats history sync failed ${e::class.simpleName}")
            }
            delay(EVERY_MS)
        }
    }

    private companion object {
        const val MAX_PAGES = 100
        const val EVERY_MS = 3 * 60 * 60 * 1000L
    }
}
