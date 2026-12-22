use super::*;

#[test]
fn search_limit_prevents_admitting_an_over_budget_directory() {
    let lab = tempfile::tempdir().unwrap();
    std::fs::write(lab.path().join("a.txt"), b"a").unwrap();
    std::fs::write(lab.path().join("b.txt"), b"b").unwrap();
    let mut paths = Vec::new();
    let mut search = SourceSearch {
        selection: Selection::default(),
        recursive: false,
        symlinks: false,
        paths: &mut paths,
        examined: 262_143,
        directories: vec![(lab.path().to_owned(), 0)],
    };
    let error = search.collect().unwrap_err();
    assert_eq!(error.to_string(), "Source search limit exceeded");
    assert!(paths.is_empty());
}
