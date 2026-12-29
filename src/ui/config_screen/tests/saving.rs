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

/// The server, its token and its library, in the file and on the screen.
type Plex = [&'static str; 3];

fn plex_text([server, token, section]: Plex) -> String {
    format!("[plex]\nserver = \"http://{server}:32400\"\ntoken = \"{token}\"\nmusic_section = \"{section}\"\n")
}

/// Starts from `a`, makes the two changes and returns the screen and its file.
fn changed_on_both_sides(
    mine: Plex,
    file: Plex,
) -> (tempfile::TempDir, std::path::PathBuf, Screen) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, plex_text(["a", "fake-a", "3"])).unwrap();
    let mut screen = ctx_for(path.clone(), Config::read(&path).unwrap());
    screen.cfg.plex.server = format!("http://{}:32400", mine[0]);
    screen.cfg.plex.token = mine[1].into();
    screen.cfg.plex.music_section = mine[2].into();
    screen.cfg.ui.scrolloff = 9;
    std::fs::write(&path, plex_text(file)).unwrap();
    (dir, path, screen)
}

fn assert_saved(path: &std::path::PathBuf, want: Plex, case: &str) {
    let on_disk = Config::read(path).unwrap();
    let want = Config::parse(&plex_text(want)).unwrap().plex;
    let got = &on_disk.plex;
    assert!(
        (&got.server, &got.token, &got.music_section)
            == (&want.server, &want.token, &want.music_section),
        "{case}: {} with library {}",
        got.server,
        got.music_section
    );
    assert_eq!(on_disk.ui.scrolloff, 9, "{case}");
}

/// A token or a library only fits its own server, whichever of them changed.
#[test]
fn a_save_never_mixes_two_servers() {
    for (mine, file) in [
        (["c", "fake-c", ""], ["b", "fake-a", "3"]),
        (["c", "fake-c", ""], ["a", "fake-a2", "3"]),
        (["c", "fake-c", ""], ["a", "fake-a", "5"]),
        (["c", "fake-a", ""], ["b", "fake-b", "3"]),
        (["a", "fake-a2", "3"], ["b", "fake-a", "3"]),
        (["a", "fake-a", "5"], ["b", "fake-b", "3"]),
    ] {
        for (answer, want) in [('o', mine), ('t', file)] {
            let case = format!("{answer}, {} and {}", mine[0], file[0]);
            let (_dir, path, mut screen) = changed_on_both_sides(mine, file);
            screen.save();
            let asked = screen.conflict_ask.clone().unwrap_or_default();
            for (i, key) in ["plex.server", "plex.token", "plex.music_section"].iter().enumerate() {
                assert_eq!(asked.iter().any(|k| k == key), mine[i] != file[i], "{case}: {asked:?}");
            }
            press(&mut screen, answer);
            assert_saved(&path, want, &case);
            assert!(!screen.dirty());
        }
    }
}

#[test]
fn the_same_new_server_on_both_sides_keeps_the_typed_token() {
    let (_dir, path, mut screen) = changed_on_both_sides(["b", "fake-b", ""], ["b", "fake-a", "8"]);
    save_then(&mut screen, 't');
    assert_saved(&path, ["b", "fake-b", "8"], "t");
}

#[test]
fn a_file_changed_back_while_asking_saves_nothing() {
    let (_dir, path, mut screen) = changed_on_both_sides(["c", "fake-c", ""], ["b", "fake-b", "8"]);
    screen.save();
    let before = plex_text(["a", "fake-a", "3"]);
    std::fs::write(&path, &before).unwrap();
    press(&mut screen, 't');
    assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
    assert!(screen.dirty() && screen.status_error, "{}", screen.status);
}

#[test]
fn a_theme_never_gets_the_overrides_of_another() {
    let _palette = theme::palette_test_lock();
    for (answer, want) in [('o', ("nord", None)), ('t', ("gruvbox-dark", Some("#112233")))] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[theme]\nname = \"gruvbox-dark\"\n").unwrap();
        let mut screen = ctx_for(path.clone(), Config::read(&path).unwrap());
        assert!(screen.set(crate::inventory::find("theme.name").unwrap(), "nord"));
        append(&path, "accent = \"#112233\"\n");
        screen.save();
        press(&mut screen, answer);
        theme_tab::reset_palette(&mut screen);
        let on_disk = Config::read(&path).unwrap().theme;
        assert_eq!((on_disk.name.as_str(), on_disk.accent.as_deref()), want, "{answer}");
    }
}

#[test]
fn taking_the_files_override_takes_its_theme() {
    let _palette = theme::palette_test_lock();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let file = |accent: &str| {
        let text = format!("[theme]\nname = \"gruvbox-dark\"\naccent = \"{accent}\"\n");
        std::fs::write(&path, text).unwrap();
    };
    file("#112233");
    let mut screen = ctx_for(path.clone(), Config::read(&path).unwrap());
    assert!(screen.set(crate::inventory::find("theme.name").unwrap(), "nord"));
    file("#445566");
    save_then(&mut screen, 't');
    theme_tab::reset_palette(&mut screen);
    let on_disk = Config::read(&path).unwrap().theme;
    assert_eq!(
        (on_disk.name.as_str(), on_disk.accent.as_deref()),
        ("gruvbox-dark", Some("#445566"))
    );
}

#[test]
fn keeping_your_values_writes_a_file_that_was_removed() {
    let (_dir, path, mut screen) = screen_with_an_edit();
    append(&path, "[ui]\nart_pct = 60\n");
    screen.save();
    std::fs::remove_file(&path).unwrap();
    press(&mut screen, 'o');
    assert_eq!(Config::read(&path).unwrap().ui.art_pct, 55);
    assert!(!screen.dirty());
}

#[test]
fn taking_the_values_of_a_removed_file_says_it_is_gone() {
    let (_dir, path, mut screen) = screen_with_an_edit();
    append(&path, "[ui]\nart_pct = 60\n");
    screen.save();
    std::fs::remove_file(&path).unwrap();
    press(&mut screen, 't');
    assert!(!path.exists() && screen.dirty() && screen.status_error);
    assert!(screen.status.contains("gone"), "{}", screen.status);
}

#[test]
fn the_status_names_only_settings_that_were_saved() {
    let (_dir, _path, mut screen) =
        changed_on_both_sides(["c", "fake-a", "3"], ["a", "fake-a", "5"]);
    save_then(&mut screen, 't');
    assert!(!screen.status.contains("plex.server"), "{}", screen.status);
}

/// A typed value can repair a bad one, so the writer alone would accept the file.
#[test]
fn a_file_with_a_bad_value_is_never_saved_over() {
    for asked in [false, true] {
        let (_dir, path, mut screen) =
            changed_on_both_sides(["c", "fake-a", "3"], ["b", "fake-b", "8"]);
        let broken = plex_text(["b", "fake-b", "8"]) + "[ui]\nscrolloff = \"many\"\n";
        for answer in ['o', 't'] {
            if asked {
                std::fs::write(&path, plex_text(["b", "fake-b", "8"])).unwrap();
                screen.save();
                assert!(screen.conflict_ask.is_some(), "{}", screen.status);
            }
            std::fs::write(&path, &broken).unwrap();
            if asked {
                press(&mut screen, answer);
            } else {
                screen.save();
            }
            assert!(std::fs::read_to_string(&path).unwrap() == broken, "{answer}, {asked}");
            assert!(screen.dirty() && screen.status_error, "{}", screen.status);
            assert!(screen.status.contains("(line "), "{}", screen.status);
        }
    }
}

#[test]
fn the_status_leaves_out_settings_changed_elsewhere() {
    let (_dir, path, mut screen) = screen_with_an_edit();
    append(&path, "[mpv]\nvolume = 40\n");
    assert!(screen.save(), "{}", screen.status);
    assert!(!screen.status.contains("mpv.volume"), "{}", screen.status);
}
