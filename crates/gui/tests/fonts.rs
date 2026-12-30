//! Which font draws what the app's own lacks. A program of its own, as what is known of the fonts is kept for good.

use slint::fontique_012::fontique::{Blob, FallbackKey, Script};
use slint::fontique_012::shared_collection;
use tinker_archive_gui::text::{Changed, clean};
use tinker_archive_gui::{fonts, ui};

const HAN: Script = Script::from_bytes(*b"Hani");

/// The names of the fonts for Han characters, as the next text that is drawn finds them.
fn for_han() -> Vec<String> {
    let mut collection = shared_collection();
    // Naming a family is what makes a collection read what has changed. Slint does so for every text.
    collection.family_id("");
    let families: Vec<_> = collection
        .fallback_families(FallbackKey::new(HAN, None))
        .collect();
    let names = families.into_iter();
    names
        .filter_map(|family| collection.family_name(family).map(str::to_owned))
        .collect()
}

#[test]
fn a_font_that_was_not_chosen_is_found_and_the_language_decides_between_those_for_han() {
    i_slint_backend_testing::init_no_event_loop();
    // Until the module is started every character counts as drawn.
    assert_eq!(clean("\u{1fbf0}.txt"), ("\u{1fbf0}.txt".to_owned(), None));
    let window = ui::AppWindow::new().expect("a window");
    fonts::start();
    let before = for_han();

    // The app's own font is one that nothing here has chosen, so this is found by looking through all there are.
    let font = include_bytes!("../ui/fonts/AtkinsonHyperlegibleNext-Regular.ttf");
    shared_collection().register_fonts(Blob::new(std::sync::Arc::new(font)), None);
    assert!(fonts::draws('\u{212e}'));
    assert_eq!(clean("\u{212e}.txt").1, None);

    // A blank that some fonts have and none draws is never shown as one.
    let (shown, how) = clean("a\u{2065}b");
    assert!(how.is_some(), "{shown:?}");

    if cfg!(target_os = "macos") {
        for c in ['\u{2603}', '\u{2654}', '\u{1f321}', '\u{1d11e}', '\u{29c9}'] {
            assert!(fonts::draws(c), "{c}");
        }
        let after = for_han();
        assert!(after.len() > before.len(), "{before:?} {after:?}");
        for (language, family) in [
            ("ja", "Hiragino Sans"),
            ("ko", "Apple SD Gothic Neo"),
            ("zh-TW", "Heiti TC"),
        ] {
            fonts::read_as(Some(language));
            let families = for_han();
            assert_eq!(families.first().map(String::as_str), Some(family));
            // Those that characters needed are still there.
            assert!(
                after.iter().all(|name| families.contains(name)),
                "{language}"
            );
        }
    }
    fonts::read_as(None);
    // Hidden is told before missing.
    assert_eq!(clean("\u{202e}\u{e000}").1, Some(Changed::Hidden));
    drop(window);
}
