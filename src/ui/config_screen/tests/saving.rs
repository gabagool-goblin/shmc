use super::*;

const BROKEN: &str = "[plex\nserver = ";

fn save_then(screen: &mut Screen, answer: char) {
    screen.save();
    assert!(screen.conflict_ask.is_some(), "{}", screen.status);
    press(screen, answer);
}

#[test]
fn failed_save_keeps_the_old_backup() {
    // The second parses as TOML, but no setting in it can be read back.
    for broken in [BROKEN, "[ui]\nscrolloff = \"many\"\n"] {
        let (dir, path, mut screen) = screen_with_an_edit();
        let backup = dir.path().join("config.toml.bak");
        std::fs::write(&backup, "good").unwrap();
        std::fs::write(&path, broken).unwrap();

        assert!(!screen.save());
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), "good", "{broken}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
        assert!(screen.dirty() && screen.status_error, "{}", screen.status);
    }
}

#[test]
fn taking_the_files_value_saves_the_other_edits() {
    let (_dir, path, mut screen) = screen_with_an_edit();
    screen.set(crate::inventory::find("ui.scrolloff").unwrap(), "9");
    append(&path, "[ui]\nart_pct = 60\n");
    save_then(&mut screen, 't');

    let on_disk = Config::read(&path).unwrap().ui;
    assert_eq!((on_disk.art_pct, on_disk.scrolloff), (60, 9));
    assert_eq!((screen.cfg.ui.art_pct, screen.cfg.ui.scrolloff), (60, 9));
    assert!(!screen.dirty());
}

#[test]
fn unreadable_file_keeps_edits_unsaved() {
    for broken in [None, Some(BROKEN)] {
        let (_dir, path, mut screen) = screen_with_an_edit();
        append(&path, "[ui]\nart_pct = 60\n");
        screen.save();
        assert!(screen.conflict_ask.is_some());
        match broken {
            Some(text) => std::fs::write(&path, text).unwrap(),
            None => std::fs::remove_file(&path).unwrap(),
        }
        press(&mut screen, 't');
        assert_eq!(screen.cfg.ui.art_pct, 55, "{broken:?}");
        assert!(screen.dirty() && screen.status_error, "{broken:?}: {}", screen.status);
    }
}

#[test]
fn taking_the_files_value_takes_what_belongs_to_it() {
    let _palette = theme::palette_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let file = |server: &str, theme: &str| {
        let text = format!(
            "[plex]\nserver = \"http://{server}:32400\"\n[theme]\nname = \"{theme}\"\naccent = \"#112233\"\n"
        );
        std::fs::write(&path, text).unwrap();
    };
    let set = |screen: &mut Screen, key: &str, value: &str| {
        assert!(screen.set(crate::inventory::find(key).unwrap(), value), "{}", screen.status);
    };
    file("one", "default");
    let mut screen = ctx_for(path.clone(), Config::read(&path).unwrap());
    set(&mut screen, "plex.server", "http://two:32400");
    set(&mut screen, "plex.music_section", "9");
    set(&mut screen, "theme.name", "nord");
    set(&mut screen, "ui.scrolloff", "9");
    file("three", "gruvbox-dark");
    save_then(&mut screen, 't');
    theme_tab::reset_palette(&mut screen);

    let on_disk = Config::read(&path).unwrap();
    assert_eq!(on_disk.plex.server, "http://three:32400");
    assert_eq!(on_disk.plex.music_section, "", "an id from another server");
    assert_eq!(on_disk.theme.name, "gruvbox-dark");
    assert_eq!(on_disk.theme.accent.as_deref(), Some("#112233"));
    assert_eq!(on_disk.ui.scrolloff, 9);
}

#[test]
fn a_new_conflict_is_asked_about_before_saving() {
    for answer in ['o', 't'] {
        let (_dir, path, mut screen) = screen_with_an_edit();
        screen.set(crate::inventory::find("ui.scrolloff").unwrap(), "9");
        append(&path, "[ui]\nart_pct = 60\n");
        screen.save();
        append(&path, "scrolloff = 3\n");
        press(&mut screen, answer);
        assert_eq!(Config::read(&path).unwrap().ui.scrolloff, 3, "{answer}: nothing written");
        assert_eq!(screen.conflict_ask.as_ref().map(Vec::len), Some(2), "{answer}");
        press(&mut screen, answer);
        let want = if answer == 'o' { (55, 9) } else { (60, 3) };
        let on_disk = Config::read(&path).unwrap().ui;
        assert_eq!((on_disk.art_pct, on_disk.scrolloff), want, "{answer}");
    }
}
