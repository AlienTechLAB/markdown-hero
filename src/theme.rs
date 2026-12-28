//! Light or dark colours, as chosen in the View menu.

use gtk::prelude::*;
use gtk::{gio, glib};
use std::path::PathBuf;

const GROUP: &str = "Appearance";
const KEY: &str = "theme";
/// The choices are `light`, `dark` and `desktop`, which follows the desktop.
const DEFAULT: &str = "dark";

/// Where the choice is kept.
pub fn settings_file() -> PathBuf {
    glib::user_config_dir().join("markdown-hero/settings.ini")
}

/// Applies the choice saved in `file`, and adds the action that changes it for
/// all windows.
pub fn set_up(app: &gtk::Application, file: PathBuf) {
    let saved = glib::KeyFile::new();
    let _ = saved.load_from_file(&file, glib::KeyFileFlags::KEEP_COMMENTS);
    let theme = saved.string(GROUP, KEY).ok();
    let theme = theme.as_deref().filter(|theme| is_known(theme));
    let theme = theme.unwrap_or(DEFAULT);
    apply(theme);

    let kind = Some(glib::VariantTy::STRING);
    let action = gio::SimpleAction::new_stateful("theme", kind, &theme.to_variant());
    action.connect_activate(move |action, theme| {
        let Some(theme) = theme.and_then(|theme| theme.str()) else {
            return;
        };
        if !is_known(theme) {
            return;
        }
        apply(theme);
        action.set_state(&theme.to_variant());
        saved.set_string(GROUP, KEY, theme);
        let folder = file.parent().expect("the file is in a folder");
        let result = std::fs::create_dir_all(folder)
            .and_then(|()| std::fs::write(&file, saved.to_data().as_bytes()));
        if let Err(error) = result {
            // The choice still holds until the app is closed.
            eprintln!("Could not save {}: {error}", file.display());
        }
    });
    app.add_action(&action);
}

fn is_known(theme: &str) -> bool {
    matches!(theme, "light" | "dark" | "desktop")
}

fn apply(theme: &str) {
    let settings = gtk::Settings::default().expect("GTK is initialised");
    // Start from what the desktop asks for.
    settings.reset_property("gtk-theme-name");
    settings.reset_property("gtk-application-prefer-dark-theme");
    if theme == "desktop" {
        return;
    }
    settings.set_gtk_application_prefer_dark_theme(theme == "dark");
    // Some themes are dark by themselves, such as Adwaita-dark.
    if theme == "light"
        && let Some(name) = settings.gtk_theme_name()
        && let Some(light) = light_name(&name)
    {
        settings.set_gtk_theme_name(Some(light));
    }
}

/// The name of the light theme that belongs to a dark one.
fn light_name(name: &str) -> Option<&str> {
    let at = name.len().checked_sub("-dark".len())?;
    let (light, end) = name.split_at_checked(at)?;
    (!light.is_empty() && end.eq_ignore_ascii_case("-dark")).then_some(light)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_light_themes() {
        assert_eq!(light_name("Adwaita-dark"), Some("Adwaita"));
        assert_eq!(light_name("Arc-Dark"), Some("Arc"));
        for name in ["Adwaita", "-dark", "", "ąęćżź"] {
            assert_eq!(light_name(name), None);
        }
    }
}
