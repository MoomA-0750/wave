//! GStreamer（playbin）で曲を鳴らす。再生の URL は wave-core の StreamResolver で解く。
//! googlevideo は範囲を付けない取り方を 403 で拒むので、URL を playbin に渡さず、core の RangeReader で
//! 範囲を区切って取ったものを appsrc で流し込む（シークされたらその位置から取り直す）。
//! 取り終えた曲（ダウンロード）は、通信せずにファイルから同じように流し込む。
//! URL は署名付きなので、ログ・画面に出さない。

use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use gst::prelude::*;
use wave_core::stream::audio_cache::AudioCache;
use wave_core::stream::range::RangeReader;
use wave_core::stream::resolver::{StreamFailure, StreamResolver};

use crate::runtime;

/// 残した分から鳴らし始めるのに要る頭の大きさ（これより少なければ、URL を調べてから鳴らす）。
const MIN_CACHED_START: u64 = 256 * 1024;

#[derive(Default)]
struct Warming {
    active: std::collections::HashSet<String>,
    failures: std::collections::HashMap<String, (u32, i64)>,
}

/// 頭を取れなかった曲をもう一度試すまでの間と回数。
const WARM_RETRY_MS: i64 = 15_000;
const WARM_MAX_ATTEMPTS: u32 = 3;

fn now_ms() -> i64 {
    static START: std::sync::LazyLock<std::time::Instant> = std::sync::LazyLock::new(std::time::Instant::now);
    START.elapsed().as_millis() as i64
}

pub struct Player {
    playbin: gst::Element,
    resolver: StreamResolver,
    /// 取り終えた曲の置き場（あればそこから鳴らす）。
    downloads: Option<Arc<wave_core::download::store::DownloadStore>>,
    /// 今流している曲の読み手と、次に読む位置（appsrc の糸から読み書きする）。
    feed: Arc<Mutex<Feed>>,
    /// 読み込みが済んだら（ASYNC_DONE）飛ぶ位置と、そのあと鳴らすか（引き取った曲を途中から鳴らす）。
    /// 読み込みの間（曲を開き始めてから ASYNC_DONE まで）はいつも Some。読み込み中のシーク・再生/一時停止はここを書き換える。
    pending_start: Arc<Mutex<Option<(u64, bool)>>>,
    /// 曲を解いている最中の play_from の数（URL を調べている間は、playbin には前の曲が残っている）。
    resolving: std::rc::Rc<std::cell::Cell<u32>>,
    /// ライブ配信の HLS を解く口（無ければライブは流せない）。
    live: Option<wave_core::stream::live::LiveClient>,
    /// 今の曲を解いた結果（再生履歴を送るのに使う。取った曲から鳴らしたときは裏で解き直す）。
    current_stream: Arc<Mutex<Option<wave_core::stream::resolver::ResolvedStream>>>,
    /// RSS のエピソードの続きから流す位置（音声の URL → ミリ秒）。
    external_resume: std::cell::RefCell<Option<Box<dyn Fn(&str) -> u64>>>,
    /// YouTube の Podcast のエピソード（動画 ID）を続きから流すための、聴いたところの引き方（聴いたところが無い曲は 0）。
    youtube_resume: std::cell::RefCell<Option<Box<dyn Fn(&str) -> u64>>>,
    /// 曲の音を残す置き場（無ければ残さない）。
    audio_cache: Option<Arc<AudioCache>>,
    /// 頭を取っている途中の曲と、取れなかった曲（回数と時刻）。
    warming: Arc<Mutex<Warming>>,
}

#[derive(Default)]
pub struct Feed {
    pub reader: Option<RangeReader>,
    /// 取り終えた曲のファイルと長さ（あれば reader の代わりに読む）。
    pub local: Option<(PathBuf, u64)>,
    pub offset: u64,
    /// 最後に取った塊（始まりの位置と中身）。demuxer は小さく何度も求めるので、ここから切り出す。
    pub cache: Option<(u64, Vec<u8>)>,
    /// 曲の音を残す置き場と、その曲の ID（残っている分はそこから読み、取った分は足す）。
    pub audio: Option<(Arc<AudioCache>, String)>,
    /// 残した分から鳴らし始めた曲: 続きが要ったときに URL を調べる口と、同じ形式か確かめる itag・長さ。
    pub source: Option<(StreamResolver, u32, u64)>,
}

impl Feed {
    /// offset から length バイト（終わりで切れる）。塊に無ければ範囲で取り直す。
    /// 流しているものの長さ。
    pub fn length(&self) -> u64 {
        self.local
            .as_ref()
            .map(|(_, l)| *l)
            .or_else(|| self.reader.as_ref().map(RangeReader::length))
            .or_else(|| self.source.as_ref().map(|(_, _, l)| *l))
            .unwrap_or(0)
    }

    /// 読み手が無ければ（残した分から鳴らし始めた曲）、今 URL を調べる。残した形式と違えば読めない。
    fn ensure_reader(&mut self) -> Result<RangeReader, wave_core::stream::range::RangeError> {
        if let Some(reader) = &self.reader {
            return Ok(reader.clone());
        }
        let (resolver, itag, length) = self.source.clone().ok_or(wave_core::stream::range::RangeError::Network)?;
        let video_id = self.audio.as_ref().map(|(_, id)| id.clone()).ok_or(wave_core::stream::range::RangeError::Network)?;
        let reader = runtime::block_on(async move {
            let stream = resolver.resolve(&video_id).await.map_err(|_| wave_core::stream::range::RangeError::Network)?;
            if stream.itag != itag || stream.content_length != Some(length) {
                return Err(wave_core::stream::range::RangeError::Rejected(0));
            }
            RangeReader::open(stream).await
        })?;
        self.reader = Some(reader.clone());
        Ok(reader)
    }

    /// 残した分から読む。足りなければ、残した分の続きから取って足してから読む（頭から途切れずに残す）。
    /// 残した分より遠く先を求められた（シーク）ときは None（残さずにネットから読む）。
    fn read_cached(&mut self, offset: u64, length: u64) -> Option<Result<Vec<u8>, wave_core::stream::range::RangeError>> {
        let (cache, id) = self.audio.clone()?;
        let total = self.length();
        let length = length.min(total.saturating_sub(offset));
        if length == 0 {
            return Some(Ok(Vec::new()));
        }
        let end = offset + length - 1;
        loop {
            if let Some(bytes) = cache.read(&id, offset, end) {
                return Some(Ok(bytes));
            }
            let have = cache.entry(&id).map_or(0, |e| e.1);
            if have >= total || offset > have + wave_core::stream::audio_cache::GAP_FILL_BYTES {
                return None;
            }
            let reader = match self.ensure_reader() {
                Ok(reader) => reader,
                Err(e) => return Some(Err(e)),
            };
            let chunk = match runtime::block_on(reader.read_chunk(have, end + 1 - have)) {
                Ok(chunk) if !chunk.is_empty() => chunk,
                Ok(_) => return None,
                Err(e) => return Some(Err(e)),
            };
            let before = have;
            cache.append(&id, have, &chunk);
            // 足せなかった（形式が替わった等）なら、残さずに読む
            if cache.entry(&id).map_or(0, |e| e.1) == before {
                return None;
            }
        }
    }

    fn read(&mut self, offset: u64, length: u64) -> Result<Vec<u8>, wave_core::stream::range::RangeError> {
        if let Some((path, total)) = &self.local {
            let length = length.min(total.saturating_sub(offset)) as usize;
            let mut bytes = vec![0; length];
            let read = std::fs::File::open(path).and_then(|mut f| {
                f.seek(SeekFrom::Start(offset))?;
                f.read_exact(&mut bytes)
            });
            return read.map(|_| bytes).map_err(|_| wave_core::stream::range::RangeError::Network);
        }
        if let Some(result) = self.read_cached(offset, length) {
            return result;
        }
        let reader = self.ensure_reader()?;
        let length = length.min(reader.length().saturating_sub(offset));
        let cached = |cache: &Option<(u64, Vec<u8>)>| {
            cache.as_ref().filter(|(start, data)| offset >= *start && offset + length <= start + data.len() as u64).map(|(start, data)| {
                let from = (offset - start) as usize;
                data[from..from + length as usize].to_vec()
            })
        };
        if let Some(bytes) = cached(&self.cache) {
            return Ok(bytes);
        }
        let chunk = runtime::block_on(reader.read_chunk(offset, length))?;
        self.cache = Some((offset, chunk));
        Ok(cached(&self.cache).unwrap_or_default())
    }
}

impl Player {
    /// 音の出口は既定（PulseAudio・PipeWire）。WAVE_AUDIO_SINK があればその要素（確かめ用の「fakesink sync=true」など）。
    pub fn new(resolver: StreamResolver, downloads: Option<Arc<wave_core::download::store::DownloadStore>>) -> Self {
        gst::init().expect("GStreamer");
        let playbin = gst::ElementFactory::make("playbin").property_from_str("flags", "audio").build().expect("playbin");
        if let Ok(sink) = std::env::var("WAVE_AUDIO_SINK") {
            // 「fakesink sync=true」のように属性も書ける
            playbin.set_property("audio-sink", gst::parse::launch(&sink).expect("audio sink"));
        }
        let feed: Arc<Mutex<Feed>> = Arc::default();
        let setup_feed = feed.clone();
        playbin.connect("source-setup", false, move |values| {
            let source = values[1].get::<gst::Element>().ok()?.downcast::<gst_app::AppSrc>().ok()?;
            configure_source(&source, setup_feed.clone());
            None
        });
        Self { playbin, resolver, downloads, feed, pending_start: Arc::default(), resolving: Default::default(), live: None, current_stream: Arc::default(), external_resume: Default::default(), youtube_resume: Default::default(), audio_cache: None, warming: Arc::default() }
    }

    /// ライブ配信を流せるようにする（HLS を GStreamer に直に読ませる）。
    pub fn with_live(mut self, live: wave_core::stream::live::LiveClient) -> Self {
        self.live = Some(live);
        self
    }

    /// 曲の音を残す（頭が残っている曲は、URL を調べずにすぐ鳴らし始める）。
    pub fn with_audio_cache(mut self, cache: Arc<AudioCache>) -> Self {
        self.audio_cache = Some(cache);
        self
    }

    /// 音の取得を拒まれた（403 など）。次は解読の準備を取り直す。
    pub async fn on_stream_rejected(&self) {
        let resolver = self.resolver.clone();
        runtime::run(async move { resolver.on_stream_rejected().await }).await;
    }

    /// 取り終えた曲か（通信せずにファイルから鳴らす）。
    pub fn is_downloaded(&self, video_id: &str) -> bool {
        self.downloads.as_ref().is_some_and(|store| store.completed(video_id).is_some())
    }

    /// ログインの世代。
    pub fn login_generation(&self) -> u64 {
        self.resolver.generation()
    }

    /// Premium 音質を使えるか（分からなければ None）。
    pub async fn premium_audio(&self) -> Option<bool> {
        let resolver = self.resolver.clone();
        runtime::run(async move { resolver.premium_audio().await }).await
    }

    /// ログアウトのとき: 残した曲の音を消す。
    pub fn clear_audio_cache(&self) {
        if let Some(cache) = &self.audio_cache {
            cache.clear();
        }
    }

    /// 次の曲の頭（1MB、30秒ほど）を先に取って残しておく（曲送りですぐ鳴らす）。
    /// 曲の頭を先に取っておく。同じ曲を取っている途中なら何もしない。失敗したら、少し置いて（呼ばれたときに）3回まで試す。
    pub fn warm(&self, video_id: &str) {
        let Some(cache) = self.audio_cache.clone() else { return };
        if !wave_core::stream::audio_cache::is_safe_id(video_id) || cache.entry(video_id).is_some_and(|e| e.1 >= wave_core::stream::audio_cache::WARM_BYTES) {
            return;
        }
        let now = now_ms();
        {
            let mut warming = self.warming.lock().unwrap();
            if warming.active.contains(video_id) {
                return;
            }
            if let Some((count, at)) = warming.failures.get(video_id)
                && (*count >= WARM_MAX_ATTEMPTS || now - at < WARM_RETRY_MS)
            {
                return;
            }
            warming.active.insert(video_id.to_string());
        }
        let (resolver, id, warming) = (self.resolver.clone(), video_id.to_string(), self.warming.clone());
        runtime::spawn(async move {
            let ok = Self::warm_bytes(&resolver, &cache, &id).await;
            let mut warming = warming.lock().unwrap();
            warming.active.remove(&id);
            if ok {
                warming.failures.remove(&id);
            } else {
                let count = warming.failures.get(&id).map_or(0, |f| f.0) + 1;
                warming.failures.insert(id, (count, now_ms()));
                eprintln!("prefetch failed attempt={count}");
            }
        });
    }

    /// 曲を解いて、頭の WARM_BYTES を残す。解けた・取れたら true（途中で切れても、取れた分は残る）。
    async fn warm_bytes(resolver: &StreamResolver, cache: &AudioCache, id: &str) -> bool {
        let Ok(stream) = resolver.resolve(id).await else { return false };
        cache.begin(&stream);
        let Ok(reader) = RangeReader::open(stream).await else { return false };
        let target = wave_core::stream::audio_cache::WARM_BYTES.min(reader.length());
        loop {
            let have = cache.entry(id).map_or(0, |e| e.1);
            if have >= target {
                return true;
            }
            let Ok(chunk) = reader.read_chunk(have, target - have).await else { return false };
            if chunk.is_empty() {
                return false;
            }
            cache.append(id, have, &chunk);
            if cache.entry(id).map_or(0, |e| e.1) == have {
                return false;
            }
        }
    }

    /// RSS のエピソードを続きから流すための、聴いたところの引き方。
    pub fn set_external_resume(&self, resume: impl Fn(&str) -> u64 + 'static) {
        *self.external_resume.borrow_mut() = Some(Box::new(resume));
    }

    /// YouTube の Podcast のエピソードを続きから流すための、聴いたところの引き方（動画 ID から。ほかの端末で聴いた分も入る）。
    pub fn set_youtube_resume(&self, resume: impl Fn(&str) -> u64 + 'static) {
        *self.youtube_resume.borrow_mut() = Some(Box::new(resume));
    }

    /// その曲を頭から鳴らす。取り終えていればファイルから、ほかは解いて範囲で取る。
    #[allow(dead_code)] // examples/play.rs が使う
    pub async fn play(&self, video_id: &str) -> Result<(), StreamFailure> {
        self.play_from(video_id, 0, true).await
    }

    /// その曲を start_ms から鳴らす（playing でなければ止めたまま用意する）。読み込みが済むまでは飛べないので、済んでから飛ぶ。
    pub async fn play_from(&self, video_id: &str, start_ms: u64, playing: bool) -> Result<(), StreamFailure> {
        // 頭から流すときは、YouTube の Podcast のエピソードなら覚えている位置から（RSS の ext: は下で同じことをする）
        let start_ms = if start_ms == 0 && !wave_core::music::feed::is_external(video_id) { self.youtube_resume.borrow().as_ref().map_or(0, |f| f(video_id)) } else { start_ms };
        // 読み込みの間の操作（シーク・再生/一時停止）を覚えておく。読み込みが済んだら（ASYNC_DONE）その位置へ飛び、鳴らすかを決める
        *self.pending_start.lock().unwrap() = Some((start_ms, playing));
        self.resolving.set(self.resolving.get() + 1);
        let _resolving = ResolvingGuard(&self.resolving);
        *self.current_stream.lock().unwrap() = None;
        // RSS のエピソード（ext:）は、音声の URL を GStreamer に直に読ませる（続きから）
        if let Some(url) = wave_core::music::feed::audio_url_of(video_id) {
            let start = if start_ms > 0 { start_ms } else { self.external_resume.borrow().as_ref().map_or(0, |f| f(url)) };
            *self.pending_start.lock().unwrap() = Some((start, playing));
            self.playbin.set_state(gst::State::Null).ok();
            // 取り終えたエピソードは、通信せずにファイルから
            let downloaded = self
                .downloads
                .as_ref()
                .filter(|store| store.completed(video_id).is_some())
                .and_then(|store| store.bytes_path(video_id))
                .and_then(|path| glib::filename_to_uri(path, None).ok());
            eprintln!("play source={}", if downloaded.is_some() { "feed-download" } else { "feed" });
            match &downloaded {
                Some(uri) => self.playbin.set_property("uri", uri.as_str()),
                None => self.playbin.set_property("uri", url),
            }
            let state = if start > 0 || !playing { gst::State::Paused } else { gst::State::Playing };
            self.playbin.set_state(state).map_err(|_| StreamFailure::Unplayable)?;
            return Ok(());
        }
        if let Some(store) = &self.downloads
            && let (Some(file), Some(path)) = (store.completed(video_id), store.bytes_path(video_id))
        {
            self.playbin.set_state(gst::State::Null).ok();
            eprintln!("play source=download");
            *self.feed.lock().unwrap() = Feed { reader: None, local: Some((path, file.length)), offset: 0, cache: None, audio: None, source: None };
            self.playbin.set_property("uri", "appsrc://");
            self.playbin.set_state(self.target_state()).map_err(|_| StreamFailure::Unplayable)?;
            // 再生履歴のために、裏で解いておく（通信できなければ送らないだけ）
            let (resolver, id, slot) = (self.resolver.clone(), video_id.to_string(), self.current_stream.clone());
            runtime::spawn(async move {
                if let Ok(stream) = resolver.resolve(&id).await {
                    let mut slot = slot.lock().unwrap();
                    if slot.is_none() {
                        *slot = Some(stream);
                    }
                }
            });
            return Ok(());
        }
        // 頭が残っている曲は、URL を調べずにすぐ鳴らし始める（続きが要ったら調べる。再生履歴のために裏でも調べておく）
        if let Some(cache) = &self.audio_cache
            && let Some((format, cached)) = cache.entry(video_id)
            && cached >= MIN_CACHED_START.min(format.length)
        {
            self.playbin.set_state(gst::State::Null).ok();
            eprintln!("play source=cache");
            *self.feed.lock().unwrap() = Feed {
                reader: None,
                local: None,
                offset: 0,
                cache: None,
                audio: Some((cache.clone(), video_id.to_string())),
                source: Some((self.resolver.clone(), format.itag, format.length)),
            };
            self.playbin.set_property("uri", "appsrc://");
            self.playbin.set_state(self.target_state()).map_err(|_| StreamFailure::Unplayable)?;
            let (resolver, id, slot) = (self.resolver.clone(), video_id.to_string(), self.current_stream.clone());
            runtime::spawn(async move {
                if let Ok(stream) = resolver.resolve(&id).await {
                    *slot.lock().unwrap() = Some(stream);
                }
            });
            return Ok(());
        }
        let resolver = self.resolver.clone();
        let id = video_id.to_string();
        let slot = self.current_stream.clone();
        let audio_cache = self.audio_cache.clone();
        let opened = runtime::run(async move {
            let stream = resolver.resolve(&id).await?;
            *slot.lock().unwrap() = Some(stream.clone());
            if let Some(cache) = &audio_cache
                && !stream.video_id.is_empty()
            {
                cache.begin(&stream);
            }
            RangeReader::open(stream).await.map_err(|_| StreamFailure::RejectedUrl)
        })
        .await;
        let reader = match opened {
            // ライブ配信は HLS で流す（長さもシークも無い。途中の位置へは飛ばない）
            Err(StreamFailure::LiveStream) if self.live.is_some() => {
                let live = self.live.clone().expect("checked above");
                let id = video_id.to_string();
                let stream = runtime::run(async move { live.resolve(&id, false).await }).await.map_err(|_| StreamFailure::LiveStream)?;
                // ライブは途中へ飛ばない。読み込み中に押された再生・一時停止だけ引き継ぐ
                let playing = self.pending_start.lock().unwrap().take().map_or(playing, |(_, p)| p);
                self.playbin.set_state(gst::State::Null).ok();
                eprintln!("play source=live");
                self.playbin.set_property("uri", stream.reveal_url());
                self.playbin.set_state(if playing { gst::State::Playing } else { gst::State::Paused }).map_err(|_| StreamFailure::Unplayable)?;
                return Ok(());
            }
            other => other?,
        };
        self.playbin.set_state(gst::State::Null).ok();
        let audio = self.audio_cache.clone().filter(|c| c.entry(video_id).is_some()).map(|c| (c, video_id.to_string()));
        *self.feed.lock().unwrap() = Feed { reader: Some(reader), local: None, offset: 0, cache: None, audio, source: None };
        self.playbin.set_property("uri", "appsrc://");
        self.playbin.set_state(self.target_state()).map_err(|_| StreamFailure::Unplayable)?;
        Ok(())
    }

    /// 今の曲を解いた結果（video_id の曲のときだけ）。
    pub fn current_stream(&self, video_id: &str) -> Option<wave_core::stream::resolver::ResolvedStream> {
        self.current_stream.lock().unwrap().clone().filter(|s| s.video_id == video_id)
    }

    /// 開いた直後に頼む状態（頭から鳴らすならすぐ Playing、途中から・止めたままなら Paused で読み込んでから決める）。
    fn target_state(&self) -> gst::State {
        match *self.pending_start.lock().unwrap() {
            Some((0, true)) | None => gst::State::Playing,
            Some(_) => gst::State::Paused,
        }
    }

    /// 曲を読み込んでいる最中か（URL を調べている間と、開いてから ASYNC_DONE まで）。
    pub fn is_loading(&self) -> bool {
        let (_, _, pending) = self.playbin.state(gst::ClockTime::ZERO);
        loading(self.resolving.get() > 0, self.pending_start.lock().unwrap().is_some(), pending != gst::State::VoidPending)
    }

    /// 再生・一時停止を切り替える。切り替えたあと鳴らすつもりかを返す。
    pub fn toggle(&self) -> bool {
        let playing = !self.wants_to_play();
        self.set_playing(playing);
        playing
    }

    /// 鳴らす・止める。読み込み中なら、読み込み終わったときに鳴らすかを書き換える（URI の無い playbin に頼んでも効かない）。
    pub fn set_playing(&self, playing: bool) {
        let loading = self.is_loading();
        {
            let mut pending = self.pending_start.lock().unwrap();
            *pending = pending_after_toggle(*pending, loading, playing);
        }
        if loading {
            // 開いて読み込んでいる最中に止められたら、Playing への移りも取りやめる（URL を調べている間は前の曲を止めるだけ）
            if !playing {
                let (_, current, pending) = self.playbin.state(gst::ClockTime::ZERO);
                if current == gst::State::Playing || pending == gst::State::Playing {
                    self.playbin.set_state(gst::State::Paused).ok();
                }
            }
            return;
        }
        self.playbin.set_state(if playing { gst::State::Playing } else { gst::State::Paused }).ok();
    }

    /// 鳴っているか、鳴らそうとしている（読み込み中）か。端末の連携のカーソルの「再生中」に使う（読み込みの間に止まっている扱いにしない）。
    pub fn wants_to_play(&self) -> bool {
        let (_, current, pending) = self.playbin.state(gst::ClockTime::ZERO);
        current == gst::State::Playing || pending == gst::State::Playing || self.pending_start.lock().unwrap().is_some_and(|(_, playing)| playing)
    }

    pub fn is_playing(&self) -> bool {
        self.playbin.current_state() == gst::State::Playing
    }

    pub fn position_ms(&self) -> Option<u64> {
        self.playbin.query_position::<gst::ClockTime>().map(|t| t.mseconds())
    }

    pub fn duration_ms(&self) -> Option<u64> {
        self.playbin.query_duration::<gst::ClockTime>().map(|t| t.mseconds())
    }

    /// 0〜1 の音量。
    pub fn set_volume(&self, volume: f64) {
        self.playbin.set_property("volume", volume.clamp(0.0, 1.0));
    }

    pub fn volume(&self) -> f64 {
        self.playbin.property("volume")
    }

    /// 曲が終わった・流せなくなったときに主スレッドで呼ぶ（返したものを持っている間だけ）。
    pub fn watch(&self, on_end: impl Fn(bool) + 'static) -> gst::bus::BusWatchGuard {
        let (pending, playbin, resolving) = (self.pending_start.clone(), self.playbin.clone(), self.resolving.clone());
        self.playbin
            .bus()
            .expect("playbin has a bus")
            .add_watch_local(move |_, message| {
                match message.view() {
                    gst::MessageView::Eos(_) => on_end(false),
                    // 途中から鳴らす曲: 読み込みが済んだので飛んでから鳴らす
                    // 次の曲の URL を調べている間に届いた前の曲の知らせでは、次の曲の行き先を使わない
                    gst::MessageView::AsyncDone(_) if resolving.get() == 0 => {
                        let taken = pending.lock().unwrap().take();
                        if let Some((position, playing)) = taken {
                            if position > 0 {
                                playbin.seek_simple(gst::SeekFlags::FLUSH | gst::SeekFlags::KEY_UNIT, gst::ClockTime::from_mseconds(position)).ok();
                            }
                            // 読み込み中に一時停止が押されていれば、鳴らさずに止めておく
                            playbin.set_state(if playing { gst::State::Playing } else { gst::State::Paused }).ok();
                        }
                    }
                    gst::MessageView::Error(e) => {
                        eprintln!("playback error: {}", e.error());
                        on_end(true);
                    }
                    _ => {}
                }
                glib::ControlFlow::Continue
            })
            .expect("one bus watch")
    }

    pub fn stop(&self) {
        self.playbin.set_state(gst::State::Null).ok();
    }

    /// 鳴らせなかった曲のあとで、前の曲の音を持ったままにしない（音を外し、読み手を空にする）。
    /// 残すと、表示は鳴らせなかった曲のまま、シークバーが前の曲の位置で動き、再生ボタンで前の曲が鳴り出す。
    pub fn abandon(&self) {
        self.playbin.set_state(gst::State::Null).ok();
        *self.feed.lock().unwrap() = Feed::default();
        *self.current_stream.lock().unwrap() = None;
        *self.pending_start.lock().unwrap() = None;
    }

    /// その位置へ飛ぶ。読み込み中なら、読み込みが済んでから飛ぶ位置として覚える（その場で飛べず捨てられるのを防ぐ）。
    pub fn seek_ms(&self, position: u64) {
        let loading = self.is_loading();
        {
            let mut pending = self.pending_start.lock().unwrap();
            let wants = pending.map_or_else(|| self.playbin.state(gst::ClockTime::ZERO).2 == gst::State::Playing, |(_, p)| p);
            *pending = pending_after_seek(*pending, loading, position, wants);
        }
        if !loading {
            self.playbin.seek_simple(gst::SeekFlags::FLUSH | gst::SeekFlags::KEY_UNIT, gst::ClockTime::from_mseconds(position)).ok();
        }
    }

    /// 画面に出す位置（読み込み中は、読み込み後に飛ぶ位置）。
    pub fn shown_position_ms(&self) -> Option<u64> {
        if self.is_loading() {
            return self.pending_start.lock().unwrap().map(|(position, _)| position);
        }
        self.position_ms()
    }
}

/// play_from の間だけ、解いている数を1つ増やしておく。
struct ResolvingGuard<'a>(&'a std::cell::Cell<u32>);

impl Drop for ResolvingGuard<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get().saturating_sub(1));
    }
}

/// 読み込み中か: URL を調べている、または開いた曲の読み込み（ASYNC_DONE）を待っている。
fn loading(resolving: bool, pending_start: bool, state_changing: bool) -> bool {
    resolving || (pending_start && state_changing)
}

/// シークのあとの「読み込み後に飛ぶ位置」。読み込み中は行き先を覚える。読み込みが済んでいても、
/// ASYNC_DONE の処理がまだなら（pending が残っていれば）同じ行き先にしておく（あとで前の位置へ戻されない）。
fn pending_after_seek(pending: Option<(u64, bool)>, loading: bool, position: u64, wants_to_play: bool) -> Option<(u64, bool)> {
    match pending {
        Some((_, playing)) => Some((position, playing)),
        None if loading => Some((position, wants_to_play)),
        None => None,
    }
}

/// 再生・一時停止のあとの「読み込み後に鳴らすか」。
fn pending_after_toggle(pending: Option<(u64, bool)>, loading: bool, playing: bool) -> Option<(u64, bool)> {
    match pending {
        Some((position, _)) => Some((position, playing)),
        None if loading => Some((0, playing)),
        None => None,
    }
}


/// appsrc を「どこからでも読める長さの決まった流れ」にし、求められた分を範囲で取って渡す。
pub fn configure_source(source: &gst_app::AppSrc, feed: Arc<Mutex<Feed>>) {
    let length = feed.lock().unwrap().length();
    source.set_format(gst::Format::Bytes);
    source.set_stream_type(gst_app::AppStreamType::RandomAccess);
    source.set_size(length as i64);
    let seek_feed = feed.clone();
    source.set_callbacks(
        gst_app::AppSrcCallbacks::builder()
            .need_data(move |source, length| {
                let mut feed = feed.lock().unwrap();
                let offset = feed.offset;
                if offset >= feed.length() {
                    let _ = source.end_of_stream();
                    return;
                }
                // 流しで読むとき（push）は長さの指定が無い（u32::MAX）ので、塊の大きさで渡す
                let want = if length == u32::MAX { wave_core::stream::range::CHUNK_SIZE } else { length as u64 };
                match feed.read(offset, want) {
                    Ok(bytes) => {
                        feed.offset = offset + bytes.len() as u64;
                        drop(feed);
                        let mut buffer = gst::Buffer::from_mut_slice(bytes);
                        buffer.get_mut().expect("new buffer").set_offset(offset);
                        let _ = source.push_buffer(buffer);
                    }
                    Err(e) => {
                        eprintln!("audio range failed at={offset}: {e}");
                        drop(feed);
                        let _ = source.end_of_stream();
                    }
                }
            })
            .seek_data(move |_, offset| {
                seek_feed.lock().unwrap().offset = offset;
                true
            })
            .build(),
    );
}

impl Drop for Player {
    fn drop(&mut self) {
        self.playbin.set_state(gst::State::Null).ok();
    }
}

#[cfg(test)]
mod pending_tests {
    use super::*;

    #[test]
    fn a_seek_while_loading_is_kept_for_after_the_load() {
        assert_eq!(pending_after_seek(Some((0, true)), true, 90_000, false), Some((90_000, true)));
        assert_eq!(pending_after_seek(None, true, 90_000, true), Some((90_000, true)));
        // 読み込みが済んでいれば、その場で飛ぶ（覚えない）
        assert_eq!(pending_after_seek(None, false, 90_000, true), None);
    }

    #[test]
    fn a_toggle_while_loading_changes_whether_it_plays_after_the_load() {
        assert_eq!(pending_after_toggle(Some((30_000, true)), true, false), Some((30_000, false)));
        assert_eq!(pending_after_toggle(Some((30_000, false)), true, true), Some((30_000, true)));
        assert_eq!(pending_after_toggle(None, false, true), None);
    }

    #[test]
    fn loading_lasts_from_resolving_until_the_load_settles() {
        assert!(loading(true, false, false));
        assert!(loading(false, true, true));
        assert!(!loading(false, true, false));
        assert!(!loading(false, false, true));
    }

    fn player() -> Player {
        let client = wave_core::innertube::InnerTube::new("ja", "JP");
        Player::new(StreamResolver::new(client, wave_core::stream::player::PlayerCipherProvider::default()), None)
    }

    #[test]
    fn seeking_and_pausing_while_resolving_are_remembered() {
        let player = player();
        *player.pending_start.lock().unwrap() = Some((0, true));
        player.resolving.set(1);
        assert!(player.is_loading());
        assert!(player.wants_to_play());
        player.seek_ms(42_000);
        assert_eq!(player.shown_position_ms(), Some(42_000));
        // 一時停止: 読み込み終わっても鳴らさない。再生ボタンも一時停止の形（鳴らすつもりでない）になる
        assert!(!player.toggle());
        assert!(!player.wants_to_play());
        assert_eq!(*player.pending_start.lock().unwrap(), Some((42_000, false)));
        // もう一度押せば鳴らすつもりに戻る
        assert!(player.toggle());
        assert_eq!(*player.pending_start.lock().unwrap(), Some((42_000, true)));
        // 解き終わって開く状態は、途中からなので一度止めて読み込む
        assert_eq!(player.target_state(), gst::State::Paused);
    }
}
