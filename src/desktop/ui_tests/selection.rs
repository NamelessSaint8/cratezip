use super::*;

#[test]
fn filtered_bulk_selection_explains_scope_and_extracts_only_matching_files() {
    let temp = tempfile::tempdir().unwrap();
    let mut ui = Ui::new();
    ui.shell("open", zip_fixture(temp.path()));
    ui.wait("source/alpha.txt");
    ui.form("input", "Filter contents", "ALPHA");
    ui.wait("1 matches");
    ui.click("Select all items");
    ui.wait("3 selected");
    ui.wait("2 hidden by filter");
    ui.click("Select matching files");
    ui.wait("1 selected");
    assert!(!ui.text().contains("hidden by filter"));
    let output = temp.path().join("matches");
    ui.answer(
        DialogKind::Save,
        "Extract to a new folder",
        Some(vec![output.clone()]),
    );
    ui.click("Extract selected to…");
    ui.wait("Extracted 1 entries");
    assert_eq!(fs::read(output.join("source/alpha.txt")).unwrap(), b"alpha");
    assert!(!output.join("source/beta.txt").exists());
    ui.dialogs_complete();
}

#[test]
fn browse_click_and_modifier_selection_extracts_only_highlighted_files() {
    let temp = tempfile::tempdir().unwrap();
    let names = [
        "a-keep.txt",
        "b-skip.txt",
        "c-keep.txt",
        "d-skip.txt",
        "e-keep.txt",
    ];
    let sources = names.map(|name| {
        let path = temp.path().join(name);
        fs::write(&path, name).unwrap();
        path
    });
    let archive = temp.path().join("selection.zip");
    crate::create(&sources, &archive).unwrap();
    let mut ui = Ui::new();
    ui.shell("open", archive);
    ui.wait("e-keep.txt");
    ui.form("input", "Filter contents", "keep");
    ui.click("e-keep.txt");
    ui.click_with("a-keep.txt", Modifiers::SHIFT);
    ui.wait("3 selected");
    let toggle = if cfg!(target_os = "macos") {
        Modifiers::META
    } else {
        Modifiers::CONTROL
    };
    ui.click_with("c-keep.txt", toggle);
    ui.wait("2 selected");
    ui.form("input", "Filter contents", "");

    let output = temp.path().join("highlighted");
    ui.answer(
        DialogKind::Save,
        "Extract to a new folder",
        Some(vec![output.clone()]),
    );
    ui.click("Extract selected to…");
    ui.wait("Extracted 2 entries");
    for name in ["a-keep.txt", "e-keep.txt"] {
        assert_eq!(fs::read(output.join(name)).unwrap(), name.as_bytes());
    }
    for name in ["b-skip.txt", "c-keep.txt", "d-skip.txt"] {
        assert!(!output.join(name).exists());
    }
    ui.click("b-skip.txt");
    ui.wait("1 selected");
    ui.click_with("d-skip.txt", toggle);
    ui.wait("2 selected");
    ui.dialogs_complete();
}

#[test]
fn browse_pages_and_toggles_selection() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("many");
    fs::create_dir_all(folder.join("empty/nested")).unwrap();
    for index in 0..151 {
        fs::write(folder.join(format!("member-{index:03}.txt")), []).unwrap();
    }
    let archive = temp.path().join("many.zip");
    crate::create(&[folder], &archive).unwrap();
    let mut ui = Ui::new();
    ui.shell("open", archive);
    ui.wait("Page 1 of 2");
    ui.click("Next");
    ui.wait("Page 2 of 2");
    ui.form("change", "Select many/member-150.txt", "true");
    ui.wait("1 selected");
    ui.click("Previous");
    ui.wait("Page 1 of 2");
    ui.wait("1 selected");
    ui.form("input", "Filter contents", "member-150");
    ui.wait("1 matches");
    assert!(!ui.text().contains("Page 1 of 2"));
    ui.form("change", "Select many/member-150.txt", "false");
    assert!(ui.text().contains("Extract all files"));
    ui.form("input", "Filter contents", "");
    ui.wait("Page 1 of 2");
    ui.form("input", "Filter contents", "member-000");
    ui.click("Select all items");
    ui.wait("154 selected");
    ui.form("change", "Select many/member-000.txt", "false");
    ui.form("input", "Filter contents", "");
    ui.click("Next");
    ui.form("change", "Select many/member-150.txt", "false");
    ui.wait("152 selected");
    let output = temp.path().join("selected-across-pages");
    ui.answer(
        DialogKind::Save,
        "Extract to a new folder",
        Some(vec![output.clone()]),
    );
    ui.click("Extract selected to…");
    ui.wait("Extracted 152 entries");
    let files = output.join("many");
    assert_eq!(fs::read_dir(&files).unwrap().count(), 150);
    assert!(files.join("empty/nested").is_dir());
    assert!(!files.join("member-000.txt").exists());
    assert!(!files.join("member-150.txt").exists());
    ui.form("input", "Filter contents", "member-150");
    ui.wait("1 matches");
    ui.shell("open", zip_fixture(temp.path()));
    ui.wait("source/alpha.txt");
    assert!(ui.text().contains("Extract all files"));
    assert!(!ui.text().contains("1 matches"));
    ui.dialogs_complete();
}

#[test]
fn browse_selects_all_in_an_archive_with_only_folders() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("folders");
    fs::create_dir_all(source.join("empty/nested")).unwrap();
    let archive = temp.path().join("empty-folders.zip");
    crate::create(&[source], &archive).unwrap();
    let mut ui = Ui::new();
    ui.shell("open", archive);
    ui.wait("folders/empty/nested");
    ui.click("Select all items");
    ui.wait("3 selected");
    ui.click("Extract selected here");
    ui.wait("Extracted 3 entries");
    assert!(
        temp.path()
            .join("empty-folders/folders/empty/nested")
            .is_dir()
    );
    ui.dialogs_complete();
}
