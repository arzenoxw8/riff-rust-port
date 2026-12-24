use crate::input::{TextInput, Typed};
use crate::lyrics::Lyrics;
use crate::net;
use crate::player::{Player, Said};
use crate::store::Store;
use crate::system::{self, Ask, Shown};
use crate::ui::artist::ArtistPage;
use crate::ui::drawer::{Drawer, Kind};
use crate::ui::home::Home;
use crate::ui::library::Library;
use crate::ui::search::Search;
use crate::ui::settings::SettingsPage;
use crate::ui::side::{Mode, Side};
use crate::ui::songs::Songs;
use crate::ui::visual::Visual;
use crate::ui::{Page, core};
use crate::widgets::{Choice, here, tv};
use crate::{actions, files, plugins};
use gpui::{AnyView, App, AppContext, Context, Entity, FocusHandle, SharedString, Subscription, Task, Window};
use riff_core::server::direct;
use std::rc::Rc;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq)]
pub enum Tab {
    Home,
    Search,
    Library,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Panel {
    Cover,
    Lyrics,
    Queue,
}

pub struct View {
    pub id: usize,
    pub page: Page,
    pub body: AnyView,
    pub settings: Option<Entity<SettingsPage>>,
}

pub enum Dialog {
    Text { title: SharedString, action: SharedString, input: Entity<TextInput>, done: Rc<dyn Fn(String, &mut App)>, fresh: bool, _typed: Subscription },
    Sure { title: SharedString, detail: SharedString, action: SharedString, done: Rc<dyn Fn(&mut App)> },
}

#[derive(Clone)]
pub enum Sheet {
    Sound(Entity<SettingsPage>),
    Presets(Entity<Drawer>),
    About(Entity<Side>),
}

pub struct Phone {
    pub store: Entity<Store>,
    pub player: Entity<Player>,
    pub tab: Tab,
    pub stack: Vec<View>,
    pub home: Entity<Home>,
    pub search: Option<Entity<Search>>,
    pub library: Option<Entity<Library>>,
    pub menu: Option<Vec<Choice>>,
    pub dialog: Option<Dialog>,
    pub sheet: Option<Sheet>,
    pub panel: Panel,
    pub open: bool,
    pub lift: f32,
    pub pan: Option<(f32, f32)>,
    pub moved: Instant,
    pub drag: Option<f32>,
    pub words: Option<Entity<Lyrics>>,
    pub parts: Option<[Entity<crate::stage::Slice>; 2]>,
    rest: Option<Task<()>>,
    pub queue: Option<Entity<Drawer>>,
    pub visual: Option<Entity<Visual>>,
    pub note: SharedString,
    pub focus: FocusHandle,
    pub wake: Option<Task<()>>,
    pub typed: bool,
    pub typing: f32,
    pub dark: Option<bool>,
    note_work: Option<Task<()>>,
    art_work: Option<Task<()>>,
    shown: Shown,
    art: SharedString,
    views: usize,
    _watch: Vec<Subscription>,
}

impl Phone {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let own = core(cx);
        let panels = plugins::all(cx).read(cx).panels.clone();
        let watch = vec![
            cx.observe(&own.store, |this, _, cx| {
                this.tell(false, cx);
                cx.notify();
            }),
            cx.observe(&own.player, |this, _, cx| {
                this.tell(false, cx);
                cx.notify();
            }),
            cx.observe(&panels, |_, _, cx| cx.notify()),
            cx.observe(&actions::downloads(cx), |_, _, cx| cx.notify()),
            cx.subscribe(&own.player, |this, _, said, cx| match said {
                Said::Song | Said::Moved => this.tell(true, cx),
                Said::Notice(text) => {
                    log::warn!("sound: {text}");
                    this.say(text.clone(), cx);
                }
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.rest = None;
                    this.home.update(cx, |h, cx| h.wake(cx));
                } else {
                    this.visual = None;
                    this.rest = Some(cx.spawn(async move |_, cx| {
                        cx.background_executor().timer(Duration::from_secs(15)).await;
                        cx.update(|cx| {
                            crate::pictures::clear(cx);
                            crate::desktop::tidy(cx).detach();
                        });
                    }));
                }
                cx.notify();
            }),
        ];
        let mut asks = system::listen();
        cx.spawn(async move |this, cx| {
            while let Some(ask) = asks.recv().await {
                if this.update(cx, |this, cx| this.answer(ask, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self {
            store: own.store,
            player: own.player,
            tab: Tab::Home,
            stack: Vec::new(),
            home: cx.new(Home::new),
            search: None,
            library: None,
            menu: None,
            dialog: None,
            sheet: None,
            panel: Panel::Cover,
            open: false,
            lift: 0.0,
            pan: None,
            moved: Instant::now(),
            drag: None,
            words: None,
            parts: None,
            rest: None,
            queue: None,
            visual: None,
            note: SharedString::default(),
            focus,
            wake: None,
            typed: false,
            typing: 0.0,
            dark: None,
            note_work: None,
            art_work: None,
            shown: Shown::default(),
            art: SharedString::default(),
            views: 0,
            _watch: watch,
        }
    }

    pub fn say(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.note = text.into();
        self.note_work = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(3200)).await;
            let _ = this.update(cx, |this, cx| {
                this.note = SharedString::default();
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn answer(&mut self, ask: Ask, cx: &mut Context<Self>) {
        log::info!("asked: {ask:?}");
        match ask {
            Ask::Pause => self.player.update(cx, |p, cx| if p.playing { p.pause(cx) }),
            Ask::Play => self.player.update(cx, |p, cx| if !p.playing { p.resume(cx) }),
            Ask::Next => self.player.update(cx, |p, cx| p.next(cx)),
            Ask::Previous => self.player.update(cx, |p, cx| p.previous(cx)),
            Ask::Seek(to) => self.player.update(cx, |p, cx| p.seek(to, cx)),
            Ask::Like => {
                if let Some(song) = self.player.read(cx).current.clone() {
                    self.store.update(cx, |s, cx| s.toggle_favorite(&song, cx));
                }
            }
            Ask::Hidden => {
                self.player.update(cx, |p, cx| p.remember(cx));
                self.store.update(cx, |s, _| s.flush());
            }
            Ask::Keyboard(height) => {
                self.typing = height;
                cx.notify();
            }
            Ask::MusicAllowed(true) => cx.defer(|cx| files::add_music(true, cx)),
            Ask::MusicAllowed(false) => self.say(format!("Riff can't list the music on {} without that permission", here()), cx),
        }
    }

    fn tell(&mut self, moved: bool, cx: &mut Context<Self>) {
        let player = self.player.read(cx);
        let Some(song) = player.current.clone() else { return };
        if !player.playing && self.shown == Shown::default() {
            return;
        }
        let now = Shown {
            title: song.title.to_string(),
            artist: song.artist.to_string(),
            duration: (player.duration * 1000.0) as i64,
            playing: player.playing,
            liked: self.store.read(cx).is_favorite(&song),
        };
        if moved || now != self.shown {
            system::show(&now, (player.position() * 1000.0) as i64);
            self.shown = now;
        }
        let cover = song.cover();
        if cover != self.art {
            self.art = cover.clone();
            self.art_work = Some(cx.spawn(async move |_, _| {
                let target = match cover.find("/api/") {
                    Some(at) => cover[at..].to_string(),
                    None => format!("/api/image-proxy?url={}", net::enc(&cover)),
                };
                let bytes = if cover.is_empty() { None } else { net::run(async move { direct::bytes(&target).await }).await.flatten() };
                system::picture(bytes.as_deref().unwrap_or_default());
            }));
        }
    }

    fn build(&mut self, page: Page, cx: &mut Context<Self>) -> View {
        self.views += 1;
        let mut settings = None;
        let body: AnyView = match page.clone() {
            Page::Settings => {
                let own = cx.new(|cx| SettingsPage::new(false, cx));
                settings = Some(own.clone());
                own.into()
            }
            Page::Albums => cx.new(|cx| Library::new(true, cx)).into(),
            Page::Artist(name) => cx.new(|cx| ArtistPage::new(name, cx)).into(),
            page => cx.new(|cx| Songs::new(page, cx)).into(),
        };
        View { id: self.views, page, body, settings }
    }

    pub fn go(&mut self, page: Page, cx: &mut Context<Self>) {
        (self.sheet, self.menu, self.typed) = (None, None, true);
        match page {
            Page::Queue => {
                self.turn(Panel::Queue, cx);
                return self.lift_up(cx);
            }
            Page::Library => {
                self.stack.clear();
                self.tab = Tab::Library;
            }
            page => {
                if self.stack.last().is_none_or(|v| v.page != page) {
                    let view = self.build(page, cx);
                    self.stack.push(view);
                    if self.stack.len() > 12 {
                        self.stack.remove(0);
                    }
                }
            }
        }
        self.lay_down(cx);
    }

    pub fn renew(&mut self, cx: &mut Context<Self>) {
        if self.stack.last().is_some_and(|v| v.page == Page::Local) {
            self.stack.pop();
            let view = self.build(Page::Local, cx);
            self.stack.push(view);
            cx.notify();
        }
    }

    pub fn leave(&mut self, cx: &mut Context<Self>) {
        self.stack.pop();
        cx.notify();
    }

    pub fn open_account(&mut self, cx: &mut Context<Self>) {
        self.go(Page::Settings, cx);
        if let Some(settings) = self.stack.last().and_then(|v| v.settings.clone()) {
            settings.update(cx, |s, cx| s.show_account(cx));
        }
    }

    pub fn lift_up(&mut self, cx: &mut Context<Self>) {
        (self.open, self.moved, self.pan) = (true, Instant::now(), None);
        self.typed = true;
        if tv() && self.panel == Panel::Cover {
            self.turn(Panel::Lyrics, cx);
        }
        cx.notify();
    }

    pub fn lay_down(&mut self, cx: &mut Context<Self>) {
        (self.open, self.moved) = (false, Instant::now());
        cx.notify();
    }

    pub fn turn(&mut self, panel: Panel, cx: &mut Context<Self>) {
        self.panel = panel;
        self.words = (panel == Panel::Lyrics).then(|| cx.new(|cx| Lyrics::new(true, cx)));
        self.queue = (panel == Panel::Queue).then(|| cx.new(|cx| Drawer::new(Kind::Next, cx)));
        cx.notify();
    }

    pub fn toggle_drawer(&mut self, kind: Kind, cx: &mut Context<Self>) {
        match kind {
            Kind::Presets => self.sheet = Some(Sheet::Presets(cx.new(|cx| Drawer::new(Kind::Presets, cx)))),
            _ => {
                self.sheet = None;
                self.turn(Panel::Queue, cx);
            }
        }
        cx.notify();
    }

    pub fn shut_drawer(&mut self, cx: &mut Context<Self>) {
        if self.sheet.take().is_none() {
            self.turn(Panel::Cover, cx);
        }
        cx.notify();
    }

    pub fn open_sound(&mut self, cx: &mut Context<Self>) {
        self.sheet = Some(Sheet::Sound(cx.new(|cx| SettingsPage::new(true, cx))));
        cx.notify();
    }

    pub fn toggle_side(&mut self, _: Mode, cx: &mut Context<Self>) {
        self.sheet = match self.sheet.take() {
            Some(Sheet::About(_)) => None,
            _ => {
                let side = cx.new(Side::new);
                side.update(cx, |s, cx| s.show(Mode::Now, cx));
                Some(Sheet::About(side))
            }
        };
        cx.notify();
    }

    pub fn toggle_stage(&mut self, cx: &mut Context<Self>) {
        self.sheet = None;
        self.lift_up(cx);
    }

    pub fn ask_text(&mut self, title: SharedString, value: SharedString, action: SharedString, done: Rc<dyn Fn(String, &mut App)>, cx: &mut Context<Self>) {
        let input = cx.new(|cx| {
            let mut input = TextInput::new(if title.as_ref() == "Playlist link" { "Link" } else { "Name" }, cx);
            input.set(value, cx);
            input
        });
        let typed = cx.subscribe(&input, |this, _, event: &Typed, cx| {
            if matches!(event, Typed::Submitted) {
                this.accept(cx);
            }
        });
        self.dialog = Some(Dialog::Text { title, action, input, done, fresh: true, _typed: typed });
        cx.notify();
    }

    pub fn ask_sure(&mut self, title: SharedString, detail: SharedString, action: SharedString, done: Rc<dyn Fn(&mut App)>, cx: &mut Context<Self>) {
        self.dialog = Some(Dialog::Sure { title, detail, action, done });
        cx.notify();
    }

    pub fn accept(&mut self, cx: &mut Context<Self>) {
        if matches!(&self.dialog, Some(Dialog::Text { input, .. }) if input.read(cx).text().trim().is_empty()) {
            return;
        }
        match self.dialog.take() {
            Some(Dialog::Text { input, done, .. }) => {
                let text = input.read(cx).text().trim().to_string();
                cx.defer(move |cx| done(text, cx));
            }
            Some(Dialog::Sure { done, .. }) => cx.defer(move |cx| done(cx)),
            None => {}
        }
        self.typed = true;
        cx.notify();
    }

    pub fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.typing > 0.0 {
            window.focus(&self.focus, cx);
            return true;
        }
        let settings = self.stack.last().and_then(|v| v.settings.clone());
        if self.menu.take().is_some() || self.dialog.take().is_some() {
            window.focus(&self.focus, cx);
        } else if plugins::shut(cx) || self.sheet.take().is_some() {
        } else if self.open && self.panel != Panel::Cover && !tv() {
            self.turn(Panel::Cover, cx);
        } else if self.open {
            self.lay_down(cx);
        } else if settings.is_some_and(|s| s.update(cx, |s, cx| s.back(cx))) || self.stack.pop().is_some() {
        } else if self.tab != Tab::Home {
            self.tab = Tab::Home;
        } else {
            return false;
        }
        cx.notify();
        true
    }
}
