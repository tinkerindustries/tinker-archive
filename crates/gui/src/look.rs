//! How the system wants every program to look: the text size and the contrast theme of Windows
//! (docs/design/gui.md, sections 15 and 16). Both may change while the app runs.

use slint::winit_030::WinitWindowAccessor;
use slint::winit_030::winit::window::Theme;
use slint::{Color, ComponentHandle, Global};

use crate::{platform, ui};

/// The colours of a contrast theme, each as 0xRRGGBB. `text` and `link` go on `window`, and `on_selected` on
/// `selected`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Contrast {
    pub window: u32,
    pub text: u32,
    pub selected: u32,
    pub on_selected: u32,
    pub disabled: u32,
    pub link: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// From 1 to 2.25.
    pub text_scale: f32,
    /// `None` unless a contrast theme is on.
    pub contrast: Option<Contrast>,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            text_scale: 1.0,
            contrast: None,
        }
    }
}

impl Look {
    /// What the system says now. `TKA_TEXT_SCALE` and `TKA_CONTRAST` try others without changing the system. They are
    /// not shown to users.
    pub fn system() -> Self {
        let read = |name| std::env::var(name).ok();
        Self {
            text_scale: read("TKA_TEXT_SCALE")
                .and_then(|value| value.parse().ok())
                .map_or_else(platform::text_scale, |scale: f32| scale.clamp(1.0, 2.25)),
            contrast: read("TKA_CONTRAST")
                .and_then(|value| parse(&value))
                .or_else(platform::contrast),
        }
    }

    /// Gives a window the colours. The text size is for `textsize.rs`.
    pub(crate) fn paint(&self, ui: &ui::AppWindow) {
        let theme = ui::Theme::get(ui);
        let Some(contrast) = self.contrast else {
            if theme.get_contrast() {
                theme.set_contrast(false);
                follow_system(ui, theme.get_dark());
            }
            return;
        };
        theme.set_contrast_window(color(contrast.window));
        theme.set_contrast_text(color(contrast.text));
        theme.set_contrast_selected(color(contrast.selected));
        theme.set_contrast_on_selected(color(contrast.on_selected));
        theme.set_contrast_disabled(color(contrast.disabled));
        theme.set_contrast_link(color(contrast.link));
        theme.set_contrast(true);
        ui.invoke_follow_scheme(is_dark(contrast.window));
    }
}

/// Puts Slint's own widgets back to the system's light or dark. They do not follow it by themselves once they have been
/// told which to use. Before the system's window is there, that is what it was.
fn follow_system(ui: &ui::AppWindow, before: bool) {
    let theme = ui.window().with_winit_window(|window| window.theme());
    ui.invoke_follow_scheme(theme.flatten().map_or(before, |theme| theme == Theme::Dark));
}

fn color(rgb: u32) -> Color {
    let [_, red, green, blue] = rgb.to_be_bytes();
    Color::from_rgb_u8(red, green, blue)
}

fn is_dark(rgb: u32) -> bool {
    let [_, red, green, blue] = rgb.to_be_bytes().map(u32::from);
    red * 299 + green * 587 + blue * 114 < 128_000
}

/// Six colours such as `000000`, in the order of [`Contrast`], with commas between them.
fn parse(text: &str) -> Option<Contrast> {
    let colours: Vec<u32> = text
        .split(',')
        .map(|part| u32::from_str_radix(part.trim(), 16).ok())
        .collect::<Option<_>>()?;
    let [window, text, selected, on_selected, disabled, link] = colours[..] else {
        return None;
    };
    Some(Contrast {
        window,
        text,
        selected,
        on_selected,
        disabled,
        link,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn six_colours_make_a_contrast_theme() {
        let theme = parse("000000, ffffff,8ee3f0,263b50,a6a6a6,75e9fc").expect("six colours");
        assert_eq!((theme.window, theme.text), (0, 0xff_ffff));
        assert_eq!((theme.disabled, theme.link), (0xa6_a6a6, 0x75_e9fc));
        assert_eq!(parse("000000,ffffff"), None);
        assert_eq!(parse("on"), None);
    }

    #[test]
    fn a_scheme_goes_with_the_windows_colour() {
        assert!(is_dark(0x00_0000) && is_dark(0x2d_3236));
        assert!(!is_dark(0xff_fef5) && !is_dark(0xff_ffff));
    }
}
