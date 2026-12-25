//! 「AI?」の印の元（調べた答え・本人の印）と、「AI 生成か Claude に調べてもらう」（Mac の AiCheckService と同じ）。
//! 答えは ~/.local/share/wave/ai_verdicts.json。中継へは曲名・アーティスト名・アルバム名だけを送る（YouTube の認証情報は持たないクライアント）。

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use wave_core::ai::bridge::{Bridge, BridgeConfig, RunError};
use wave_core::ai::check::{self, AiCheckResult, AiVerdict, AiVerdicts};
use wave_core::ai::spec::AGENT_JSON;
use wave_core::music::models::Song;

use crate::{runtime, s};

/// 知らせ（短い文）か、結果（曲と答え）。画面の側が受ける。
pub enum Outcome {
    Message(&'static str),
    Report(Song, AiCheckResult),
}

type Listener = Box<dyn Fn() -> bool>;

pub struct AiCheck {
    verdicts: RefCell<AiVerdicts>,
    checking: RefCell<HashSet<String>>,
    /// 印を出すか（設定）。
    enabled: Cell<bool>,
    listeners: RefCell<Vec<Listener>>,
}

fn path() -> std::path::PathBuf {
    glib::user_data_dir().join("wave").join("ai_verdicts.json")
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

impl AiCheck {
    pub fn open(enabled: bool) -> Rc<Self> {
        let verdicts = std::fs::read_to_string(path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        Rc::new(Self { verdicts: RefCell::new(verdicts), checking: Default::default(), enabled: Cell::new(enabled), listeners: Default::default() })
    }

    /// 曲の行に「AI?」を出すか。
    pub fn marks(&self, song: &Song) -> bool {
        self.enabled.get() && self.verdicts.borrow().is_suspected(song)
    }

    pub fn set_enabled(&self, on: bool) {
        self.enabled.set(on);
        self.changed();
    }

    pub fn checking(&self, video_id: &str) -> bool {
        self.checking.borrow().contains(video_id)
    }

    /// 印が変わるたびに呼ぶ（部品が消えたら外れる）。
    pub fn watch<W: glib::prelude::ObjectType>(&self, widget: &W, f: impl Fn(&W) + 'static) {
        let weak = glib::object::WeakRef::new();
        weak.set(Some(widget));
        f(widget);
        self.listeners.borrow_mut().push(Box::new(move || match weak.upgrade() {
            Some(widget) => {
                f(&widget);
                true
            }
            None => false,
        }));
    }

    fn changed(&self) {
        let listeners = std::mem::take(&mut *self.listeners.borrow_mut());
        let kept: Vec<_> = listeners.into_iter().filter(|l| l()).collect();
        let mut current = self.listeners.borrow_mut();
        let added = std::mem::take(&mut *current);
        *current = kept;
        current.extend(added);
    }

    /// 調べる。調べ済みなら（本人の印でなければ）その答えをそのまま返す。again ならやり直す。
    pub fn check(self: &Rc<Self>, config: Option<BridgeConfig>, song: Song, again: bool, show: Rc<dyn Fn(Outcome)>) {
        if self.checking(&song.video_id) {
            return;
        }
        if !again {
            let known = self.verdicts.borrow().by_song.get(&song.video_id).filter(|r| !r.by_user).cloned();
            if let Some(result) = known {
                return show(Outcome::Report(song, result));
            }
        }
        let (Some(config), Some(body)) = (config, check::body(AGENT_JSON, &song)) else {
            return show(Outcome::Message(s::ai_chat_claude_isnt_connected_yet_connect()));
        };
        self.checking.borrow_mut().insert(song.video_id.clone());
        show(Outcome::Message(s::ai_check_asking_claude_ellipsis()));
        let this = self.clone();
        glib::spawn_future_local(async move {
            let bridge = Bridge::new(config);
            let answer = runtime::run(async move { bridge.run_once(body).await }).await;
            this.checking.borrow_mut().remove(&song.video_id);
            let result = match answer.and_then(|json| check::parse(&json, now_ms()).ok_or(RunError::Unreadable)) {
                Ok(result) => result,
                Err(RunError::NotReady) => return show(Outcome::Message(s::ai_not_ready())),
                Err(RunError::Unauthorized) => return show(Outcome::Message(s::ai_chat_the_claude_bridge_refused_the())),
                Err(RunError::Unreachable) => return show(Outcome::Message(s::ai_chat_couldnt_reach_the_claude_bridge())),
                Err(RunError::Unreadable) => return show(Outcome::Message(s::ai_check_couldnt_read_claudes_answer())),
            };
            // 本人が手で付けた印は上書きしない（結果の画面には出す）
            let by_user = this.verdicts.borrow().by_song.get(&song.video_id).is_some_and(|r| r.by_user);
            if !by_user {
                this.verdicts.borrow_mut().record(result.clone(), &song);
                this.save();
            }
            show(Outcome::Report(song, result));
        });
    }

    /// 本人が手で決める（AI 生成として印を付ける／AI ではないとする）。
    pub fn mark(&self, song: &Song, ai: bool) {
        let result = AiCheckResult {
            verdict: if ai { AiVerdict::AiGenerated } else { AiVerdict::LikelyHuman },
            confidence: "high".into(),
            reason: if ai { s::ai_check_marked_as_ai_generated_by() } else { s::ai_check_marked_as_not_ai_by() }.into(),
            by_user: true,
            at_ms: now_ms(),
        };
        self.verdicts.borrow_mut().record(result, song);
        self.save();
    }

    /// 手で付けた印・調べた答えを消す。
    pub fn forget(&self, song: &Song) {
        self.verdicts.borrow_mut().forget(song);
        self.save();
    }

    fn save(&self) {
        let path = path();
        let text = serde_json::to_string(&*self.verdicts.borrow()).expect("plain data");
        let written = std::fs::create_dir_all(path.parent().expect("has a parent")).and_then(|_| std::fs::write(&path, text));
        if let Err(e) = written {
            eprintln!("ai verdicts save failed: {}", e.kind());
        }
        self.changed();
    }
}
