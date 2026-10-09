//! Rebindable controls: actions, triggers and per-mode profiles.
//!
//! Triggers are stored as readable strings such as `"Ctrl+Wheel Up"`, `"Shift+R"`,
//! `"Mouse Middle"` or `"Double Mouse Left"`. Key names follow egui's `Key::name()`.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::str::FromStr;

/// Where a binding applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Gallery,
    Viewer,
    Compare,
    Editor,
}

impl Mode {
    pub const ALL: [Mode; 4] = [Mode::Gallery, Mode::Viewer, Mode::Compare, Mode::Editor];

    pub fn label(self) -> &'static str {
        match self {
            Mode::Gallery => "Gallery",
            Mode::Viewer => "Viewer",
            Mode::Compare => "Compare",
            Mode::Editor => "Editor",
        }
    }
}

macro_rules! actions {
    ($( $variant:ident => $name:literal, $label:literal ;)*) => {
        /// Everything a user can bind.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum Action {
            $( $variant, )*
        }

        impl Action {
            pub const ALL: &'static [Action] = &[ $( Action::$variant, )* ];

            pub fn name(self) -> &'static str {
                match self { $( Action::$variant => $name, )* }
            }

            pub fn label(self) -> &'static str {
                match self { $( Action::$variant => $label, )* }
            }

            pub fn from_name(s: &str) -> Option<Self> {
                match s { $( $name => Some(Action::$variant), )* _ => None }
            }
        }
    };
}

actions! {
    NextImage => "next_image", "Следующее изображение";
    PrevImage => "prev_image", "Предыдущее изображение";
    FirstImage => "first_image", "Первое в папке";
    LastImage => "last_image", "Последнее в папке";
    ZoomIn => "zoom_in", "Увеличить";
    ZoomOut => "zoom_out", "Уменьшить";
    FitToWindow => "fit", "Вписать в окно";
    ActualSize => "actual_size", "Масштаб 100%";
    ToggleFitActual => "toggle_fit_actual", "Вписать / 100%";
    ToggleFullscreen => "fullscreen", "Полный экран";
    Close => "close", "Закрыть / назад";
    NavBack => "nav_back", "Назад (как в браузере)";
    NavForward => "nav_forward", "Вперёд (как в браузере)";
    RotateCw => "rotate_cw", "Повернуть по часовой";
    RotateCcw => "rotate_ccw", "Повернуть против часовой";
    Delete => "delete", "Удалить в корзину";
    Rename => "rename", "Переименовать";
    Slideshow => "slideshow", "Слайд-шоу";
    ToggleInfo => "info", "Панель информации";
    OpenEditor => "editor", "Редактор";
    AddToCompare => "add_to_compare", "Добавить к сравнению";
    PlayPause => "play_pause", "Пауза / воспроизведение анимации";
    PrevFrame => "prev_frame", "Предыдущий кадр";
    NextFrame => "next_frame", "Следующий кадр";
    Rating0 => "rating_0", "Рейтинг: нет";
    Rating1 => "rating_1", "Рейтинг: 1";
    Rating2 => "rating_2", "Рейтинг: 2";
    Rating3 => "rating_3", "Рейтинг: 3";
    Rating4 => "rating_4", "Рейтинг: 4";
    Rating5 => "rating_5", "Рейтинг: 5";
    ToggleFavorite => "favorite", "Избранное";
    QuickTag1 => "quick_tag_1", "Быстрый тег 1";
    QuickTag2 => "quick_tag_2", "Быстрый тег 2";
    QuickTag3 => "quick_tag_3", "Быстрый тег 3";
    QuickTag4 => "quick_tag_4", "Быстрый тег 4";
    QuickTag5 => "quick_tag_5", "Быстрый тег 5";
    QuickTag6 => "quick_tag_6", "Быстрый тег 6";
    QuickTag7 => "quick_tag_7", "Быстрый тег 7";
    QuickTag8 => "quick_tag_8", "Быстрый тег 8";
    QuickTag9 => "quick_tag_9", "Быстрый тег 9";
    EditTags => "edit_tags", "Теги…";
    CopyImage => "copy_image", "Копировать изображение";
    CopyPath => "copy_path", "Копировать путь";
    ShowInFolder => "show_in_folder", "Показать в файловом менеджере";
    OpenSelected => "open", "Открыть";
    SelectAll => "select_all", "Выделить всё";
    CompareSelected => "compare_selected", "Сравнить выделенные";
    ThumbsBigger => "thumbs_bigger", "Крупнее миниатюры";
    ThumbsSmaller => "thumbs_smaller", "Мельче миниатюры";
    Find => "find", "Поиск по имени";
    Rescan => "rescan", "Пересканировать";
    Undo => "undo", "Отменить";
    Redo => "redo", "Повторить";
    Save => "save", "Сохранить копию";
    CopyResult => "copy_result", "Копировать результат";
    DeleteObject => "delete_object", "Удалить объект";
    Settings => "settings", "Настройки";
}

/// Browser-style "back": the side mouse button and Alt+Left.
pub fn nav_back_triggers() -> Vec<Trigger> {
    vec![
        Trigger::with(Mods::NONE, Input::Click(MouseButton::Back)),
        Trigger::with(
            Mods {
                ctrl: false,
                shift: false,
                alt: true,
            },
            Input::Key("Left".into()),
        ),
    ]
}

/// Browser-style "forward": the side mouse button and Alt+Right.
pub fn nav_forward_triggers() -> Vec<Trigger> {
    vec![
        Trigger::with(Mods::NONE, Input::Click(MouseButton::Forward)),
        Trigger::with(
            Mods {
                ctrl: false,
                shift: false,
                alt: true,
            },
            Input::Key("Right".into()),
        ),
    ]
}

impl Action {
    /// Rating for `Rating0..=Rating5`.
    pub fn rating(self) -> Option<u8> {
        match self {
            Action::Rating0 => Some(0),
            Action::Rating1 => Some(1),
            Action::Rating2 => Some(2),
            Action::Rating3 => Some(3),
            Action::Rating4 => Some(4),
            Action::Rating5 => Some(5),
            _ => None,
        }
    }

    /// Slot 1..=9 for quick tag actions.
    pub fn quick_tag(self) -> Option<usize> {
        let slots = [
            Action::QuickTag1,
            Action::QuickTag2,
            Action::QuickTag3,
            Action::QuickTag4,
            Action::QuickTag5,
            Action::QuickTag6,
            Action::QuickTag7,
            Action::QuickTag8,
            Action::QuickTag9,
        ];
        slots.iter().position(|a| *a == self).map(|i| i + 1)
    }
}

impl Serialize for Action {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.name())
    }
}

impl<'de> Deserialize<'de> for Action {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Action::from_name(&s).ok_or_else(|| serde::de::Error::custom(format!("unknown action {s}")))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl Mods {
    pub const NONE: Mods = Mods {
        ctrl: false,
        shift: false,
        alt: false,
    };
    pub const CTRL: Mods = Mods {
        ctrl: true,
        shift: false,
        alt: false,
    };
    pub const SHIFT: Mods = Mods {
        ctrl: false,
        shift: true,
        alt: false,
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

impl MouseButton {
    fn name(self) -> &'static str {
        match self {
            MouseButton::Left => "Left",
            MouseButton::Right => "Right",
            MouseButton::Middle => "Middle",
            MouseButton::Back => "Back",
            MouseButton::Forward => "Forward",
        }
    }

    fn from_name(s: &str) -> Option<Self> {
        Some(match s {
            "Left" => MouseButton::Left,
            "Right" => MouseButton::Right,
            "Middle" => MouseButton::Middle,
            "Back" => MouseButton::Back,
            "Forward" => MouseButton::Forward,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Input {
    /// egui key name, e.g. `"Right"`, `"PageDown"`, `"F11"`, `"A"`, `"1"`.
    Key(String),
    WheelUp,
    WheelDown,
    Click(MouseButton),
    DoubleClick(MouseButton),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Trigger {
    pub mods: Mods,
    pub input: Input,
}

impl Trigger {
    pub fn key(name: &str) -> Self {
        Self {
            mods: Mods::NONE,
            input: Input::Key(name.to_string()),
        }
    }

    pub fn with(mods: Mods, input: Input) -> Self {
        Self { mods, input }
    }
}

impl fmt::Display for Trigger {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.mods.ctrl {
            f.write_str("Ctrl+")?;
        }
        if self.mods.alt {
            f.write_str("Alt+")?;
        }
        if self.mods.shift {
            f.write_str("Shift+")?;
        }
        match &self.input {
            Input::Key(k) => f.write_str(k),
            Input::WheelUp => f.write_str("Wheel Up"),
            Input::WheelDown => f.write_str("Wheel Down"),
            Input::Click(b) => write!(f, "Mouse {}", b.name()),
            Input::DoubleClick(b) => write!(f, "Double Mouse {}", b.name()),
        }
    }
}

impl FromStr for Trigger {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let mut mods = Mods::NONE;
        let mut rest = s.trim();
        loop {
            if let Some(r) = rest.strip_prefix("Ctrl+") {
                mods.ctrl = true;
                rest = r;
            } else if let Some(r) = rest.strip_prefix("Alt+") {
                mods.alt = true;
                rest = r;
            } else if let Some(r) = rest.strip_prefix("Shift+") {
                mods.shift = true;
                rest = r;
            } else {
                break;
            }
        }
        let input = match rest {
            "" => return Err(format!("empty trigger in {s:?}")),
            "Wheel Up" => Input::WheelUp,
            "Wheel Down" => Input::WheelDown,
            _ => {
                if let Some(b) = rest.strip_prefix("Double Mouse ") {
                    Input::DoubleClick(MouseButton::from_name(b).ok_or_else(|| format!("unknown button {b}"))?)
                } else if let Some(b) = rest.strip_prefix("Mouse ") {
                    Input::Click(MouseButton::from_name(b).ok_or_else(|| format!("unknown button {b}"))?)
                } else {
                    Input::Key(rest.to_string())
                }
            }
        };
        Ok(Trigger { mods, input })
    }
}

impl Serialize for Trigger {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Trigger {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

/// Bindings of one mode: action → triggers.
pub type Profile = BTreeMap<Action, Vec<Trigger>>;

/// All profiles. Stored in `settings.toml` under `[controls.<mode>]`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Controls {
    pub gallery: Profile,
    pub viewer: Profile,
    pub compare: Profile,
    pub editor: Profile,
}

impl Default for Controls {
    fn default() -> Self {
        Preset::Picasa.controls()
    }
}

/// Built-in presets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    /// Wheel flips images (like Picasa).
    Picasa,
    /// Wheel zooms (like most viewers).
    WheelZoom,
}

impl Preset {
    pub const ALL: [Preset; 2] = [Preset::Picasa, Preset::WheelZoom];

    pub fn label(self) -> &'static str {
        match self {
            Preset::Picasa => "Как в Picasa (колесо — листание)",
            Preset::WheelZoom => "Колесо — зум",
        }
    }

    pub fn controls(self) -> Controls {
        let k = Trigger::key;
        let ctrl = |name: &str| Trigger::with(Mods::CTRL, Input::Key(name.into()));
        let shift = |name: &str| Trigger::with(Mods::SHIFT, Input::Key(name.into()));
        let wheel_up = Trigger::with(Mods::NONE, Input::WheelUp);
        let wheel_down = Trigger::with(Mods::NONE, Input::WheelDown);
        let ctrl_wheel_up = Trigger::with(Mods::CTRL, Input::WheelUp);
        let ctrl_wheel_down = Trigger::with(Mods::CTRL, Input::WheelDown);
        let dbl_left = Trigger::with(Mods::NONE, Input::DoubleClick(MouseButton::Left));
        let middle = Trigger::with(Mods::NONE, Input::Click(MouseButton::Middle));

        let mut viewer = Profile::new();
        let (next, prev, zin, zout) = match self {
            Preset::Picasa => (
                vec![wheel_down.clone(), k("Right"), k("PageDown")],
                vec![wheel_up.clone(), k("Left"), k("PageUp")],
                vec![ctrl_wheel_up.clone(), k("Plus"), k("Equals")],
                vec![ctrl_wheel_down.clone(), k("Minus")],
            ),
            Preset::WheelZoom => (
                vec![k("Right"), k("PageDown"), ctrl_wheel_down.clone()],
                vec![k("Left"), k("PageUp"), ctrl_wheel_up.clone()],
                vec![wheel_up.clone(), k("Plus"), k("Equals")],
                vec![wheel_down.clone(), k("Minus")],
            ),
        };
        viewer.insert(Action::NextImage, next);
        viewer.insert(Action::PrevImage, prev);
        viewer.insert(Action::ZoomIn, zin);
        viewer.insert(Action::ZoomOut, zout);
        // Double click switches full screen (as in Picasa); 0 / 1 fit and show 100%.
        viewer.insert(Action::ToggleFullscreen, vec![k("F11"), k("F"), dbl_left.clone()]);
        viewer.insert(Action::ToggleFitActual, vec![]);
        viewer.insert(Action::FitToWindow, vec![k("0")]);
        viewer.insert(Action::ActualSize, vec![k("1")]);
        viewer.insert(Action::FirstImage, vec![k("Home")]);
        viewer.insert(Action::LastImage, vec![k("End")]);
        viewer.insert(Action::Close, vec![k("Escape"), middle.clone()]);
        viewer.insert(Action::NavBack, nav_back_triggers());
        viewer.insert(Action::NavForward, nav_forward_triggers());
        viewer.insert(Action::RotateCw, vec![k("R")]);
        viewer.insert(Action::RotateCcw, vec![shift("R")]);
        viewer.insert(Action::Delete, vec![k("Delete")]);
        viewer.insert(Action::Slideshow, vec![k("Space")]);
        viewer.insert(Action::PlayPause, vec![k("Space")]);
        viewer.insert(Action::PrevFrame, vec![k("Comma")]);
        viewer.insert(Action::NextFrame, vec![k("Period")]);
        viewer.insert(Action::ToggleInfo, vec![k("I")]);
        viewer.insert(Action::OpenEditor, vec![k("E")]);
        viewer.insert(Action::AddToCompare, vec![k("C")]);
        viewer.insert(Action::Rating0, vec![ctrl("0")]);
        viewer.insert(Action::Rating1, vec![ctrl("1")]);
        viewer.insert(Action::Rating2, vec![ctrl("2")]);
        viewer.insert(Action::Rating3, vec![ctrl("3")]);
        viewer.insert(Action::Rating4, vec![ctrl("4")]);
        viewer.insert(Action::Rating5, vec![ctrl("5")]);
        viewer.insert(Action::ToggleFavorite, vec![k("H")]);
        viewer.insert(Action::EditTags, vec![k("T")]);
        viewer.insert(Action::CopyImage, vec![ctrl("C")]);
        viewer.insert(
            Action::CopyPath,
            vec![Trigger::with(
                Mods {
                    ctrl: true,
                    shift: true,
                    alt: false,
                },
                Input::Key("C".into()),
            )],
        );
        viewer.insert(Action::Rename, vec![k("F2")]);
        viewer.insert(Action::ShowInFolder, vec![ctrl("E")]);
        viewer.insert(Action::Settings, vec![ctrl("Comma")]);
        for (i, a) in [
            Action::QuickTag1,
            Action::QuickTag2,
            Action::QuickTag3,
            Action::QuickTag4,
            Action::QuickTag5,
            Action::QuickTag6,
            Action::QuickTag7,
            Action::QuickTag8,
            Action::QuickTag9,
        ]
        .into_iter()
        .enumerate()
        {
            viewer.insert(
                a,
                vec![Trigger::with(
                    Mods {
                        ctrl: false,
                        shift: false,
                        alt: true,
                    },
                    Input::Key((i + 1).to_string()),
                )],
            );
        }

        let mut gallery = Profile::new();
        gallery.insert(Action::OpenSelected, vec![k("Enter")]);
        gallery.insert(Action::NavBack, nav_back_triggers());
        gallery.insert(Action::NavForward, nav_forward_triggers());
        gallery.insert(Action::SelectAll, vec![ctrl("A")]);
        gallery.insert(Action::Delete, vec![k("Delete")]);
        gallery.insert(Action::Rename, vec![k("F2")]);
        gallery.insert(Action::CompareSelected, vec![k("C")]);
        gallery.insert(
            Action::ThumbsBigger,
            vec![ctrl_wheel_up.clone(), ctrl("Plus"), ctrl("Equals")],
        );
        gallery.insert(Action::ThumbsSmaller, vec![ctrl_wheel_down.clone(), ctrl("Minus")]);
        gallery.insert(Action::Find, vec![ctrl("F")]);
        gallery.insert(Action::Rescan, vec![k("F5")]);
        gallery.insert(Action::RotateCw, vec![ctrl("R")]);
        gallery.insert(
            Action::RotateCcw,
            vec![Trigger::with(
                Mods {
                    ctrl: true,
                    shift: true,
                    alt: false,
                },
                Input::Key("R".into()),
            )],
        );
        gallery.insert(Action::CopyImage, vec![ctrl("C")]);
        gallery.insert(Action::CopyPath, viewer[&Action::CopyPath].clone());
        gallery.insert(Action::ShowInFolder, vec![ctrl("E")]);
        gallery.insert(Action::EditTags, vec![k("T")]);
        gallery.insert(Action::ToggleFavorite, vec![k("H")]);
        gallery.insert(Action::ToggleFullscreen, vec![k("F11")]);
        gallery.insert(Action::Settings, vec![ctrl("Comma")]);
        for a in [
            Action::Rating0,
            Action::Rating1,
            Action::Rating2,
            Action::Rating3,
            Action::Rating4,
            Action::Rating5,
        ] {
            gallery.insert(a, viewer[&a].clone());
        }
        for slot in 1..=9 {
            if let Some(a) = Action::ALL.iter().copied().find(|a| a.quick_tag() == Some(slot)) {
                gallery.insert(a, viewer[&a].clone());
            }
        }

        let mut compare = Profile::new();
        compare.insert(
            Action::ZoomIn,
            vec![wheel_up.clone(), ctrl_wheel_up.clone(), k("Plus"), k("Equals")],
        );
        compare.insert(
            Action::ZoomOut,
            vec![wheel_down.clone(), ctrl_wheel_down.clone(), k("Minus")],
        );
        compare.insert(Action::FitToWindow, vec![k("0"), dbl_left]);
        compare.insert(Action::ActualSize, vec![k("1")]);
        compare.insert(Action::Close, vec![k("Escape"), middle]);
        compare.insert(Action::NavBack, nav_back_triggers());
        compare.insert(Action::ToggleFullscreen, vec![k("F11"), k("F")]);
        for a in [
            Action::Rating0,
            Action::Rating1,
            Action::Rating2,
            Action::Rating3,
            Action::Rating4,
            Action::Rating5,
            Action::ToggleFavorite,
        ] {
            compare.insert(a, viewer[&a].clone());
        }

        let mut editor = Profile::new();
        editor.insert(Action::Undo, vec![ctrl("Z")]);
        editor.insert(
            Action::Redo,
            vec![
                ctrl("Y"),
                Trigger::with(
                    Mods {
                        ctrl: true,
                        shift: true,
                        alt: false,
                    },
                    Input::Key("Z".into()),
                ),
            ],
        );
        editor.insert(Action::Save, vec![ctrl("S")]);
        editor.insert(Action::CopyResult, vec![ctrl("C")]);
        editor.insert(Action::Close, vec![k("Escape")]);
        editor.insert(Action::NavBack, nav_back_triggers());
        editor.insert(Action::DeleteObject, vec![k("Delete")]);
        editor.insert(Action::ZoomIn, vec![ctrl_wheel_up, k("Plus"), k("Equals")]);
        editor.insert(Action::ZoomOut, vec![ctrl_wheel_down, k("Minus")]);
        editor.insert(Action::FitToWindow, vec![k("0")]);
        editor.insert(Action::ActualSize, vec![k("1")]);

        Controls {
            gallery,
            viewer,
            compare,
            editor,
        }
    }
}

impl Controls {
    pub fn profile(&self, mode: Mode) -> &Profile {
        match mode {
            Mode::Gallery => &self.gallery,
            Mode::Viewer => &self.viewer,
            Mode::Compare => &self.compare,
            Mode::Editor => &self.editor,
        }
    }

    pub fn profile_mut(&mut self, mode: Mode) -> &mut Profile {
        match mode {
            Mode::Gallery => &mut self.gallery,
            Mode::Viewer => &mut self.viewer,
            Mode::Compare => &mut self.compare,
            Mode::Editor => &mut self.editor,
        }
    }

    /// Resets one profile to the defaults of a preset.
    pub fn reset_profile(&mut self, mode: Mode, preset: Preset) {
        *self.profile_mut(mode) = preset.controls().profile(mode).clone();
    }

    /// Triggers bound to more than one action within the same mode.
    /// `PlayPause` and `Slideshow` share `Space` on purpose; the viewer decides by context.
    pub fn conflicts(&self, mode: Mode) -> Vec<(Trigger, Vec<Action>)> {
        let mut by_trigger: BTreeMap<&Trigger, Vec<Action>> = BTreeMap::new();
        for (action, triggers) in self.profile(mode) {
            for t in triggers {
                by_trigger.entry(t).or_default().push(*action);
            }
        }
        by_trigger
            .into_iter()
            .filter(|(_, actions)| actions.len() > 1 && !is_contextual_pair(actions))
            .map(|(t, a)| (t.clone(), a))
            .collect()
    }
}

fn is_contextual_pair(actions: &[Action]) -> bool {
    actions.len() == 2 && actions.contains(&Action::PlayPause) && actions.contains(&Action::Slideshow)
}

/// Fast reverse lookup trigger → actions, built from a profile.
#[derive(Clone, Debug, Default)]
pub struct BindingMap {
    map: HashMap<Trigger, Vec<Action>>,
}

impl BindingMap {
    pub fn new(profile: &Profile) -> Self {
        let mut map: HashMap<Trigger, Vec<Action>> = HashMap::new();
        for (action, triggers) in profile {
            for t in triggers {
                map.entry(t.clone()).or_default().push(*action);
            }
        }
        Self { map }
    }

    /// Actions for a trigger. For keys, a missing exact match retries without Shift,
    /// because symbols like `+` need Shift on many layouts.
    pub fn lookup(&self, trigger: &Trigger) -> &[Action] {
        if let Some(a) = self.map.get(trigger) {
            return a;
        }
        if trigger.mods.shift && matches!(trigger.input, Input::Key(_)) {
            let mut t = trigger.clone();
            t.mods.shift = false;
            if let Some(a) = self.map.get(&t) {
                return a;
            }
        }
        &[]
    }

    pub fn is_bound(&self, trigger: &Trigger) -> bool {
        !self.lookup(trigger).is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trigger_string_roundtrip() {
        for s in [
            "Right",
            "Ctrl+Wheel Up",
            "Shift+R",
            "Mouse Middle",
            "Double Mouse Left",
            "Ctrl+Alt+Shift+F11",
            "Plus",
        ] {
            let t: Trigger = s.parse().unwrap();
            assert_eq!(t.to_string(), s);
        }
        assert!("Mouse Nope".parse::<Trigger>().is_err());
        assert!("Ctrl+".parse::<Trigger>().is_err());
    }

    #[test]
    fn default_viewer_bindings_match_spec() {
        let c = Controls::default();
        let m = BindingMap::new(&c.viewer);
        assert_eq!(m.lookup(&Trigger::key("Right")), &[Action::NextImage]);
        assert_eq!(
            m.lookup(&Trigger::with(Mods::NONE, Input::WheelDown)),
            &[Action::NextImage]
        );
        assert_eq!(m.lookup(&Trigger::with(Mods::CTRL, Input::WheelUp)), &[Action::ZoomIn]);
        assert_eq!(
            m.lookup(&Trigger::with(Mods::SHIFT, Input::Key("R".into()))),
            &[Action::RotateCcw]
        );
        // Shift+Plus falls back to Plus.
        assert_eq!(
            m.lookup(&Trigger::with(Mods::SHIFT, Input::Key("Plus".into()))),
            &[Action::ZoomIn]
        );
    }

    #[test]
    fn presets_have_no_conflicts() {
        for p in Preset::ALL {
            let c = p.controls();
            for mode in Mode::ALL {
                assert!(c.conflicts(mode).is_empty(), "{p:?} {mode:?}: {:?}", c.conflicts(mode));
            }
        }
    }

    #[test]
    fn conflicts_are_found() {
        let mut c = Controls::default();
        c.viewer.insert(Action::OpenEditor, vec![Trigger::key("Right")]);
        let conflicts = c.conflicts(Mode::Viewer);
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].0, Trigger::key("Right"));
    }

    #[test]
    fn controls_toml_roundtrip() {
        let c = Preset::WheelZoom.controls();
        let s = toml::to_string(&c).unwrap();
        assert!(s.contains("next_image"));
        let back: Controls = toml::from_str(&s).unwrap();
        assert_eq!(back, c);
    }
}
