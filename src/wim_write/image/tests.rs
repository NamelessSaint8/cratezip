use super::*;

#[test]
fn generated_parent_paths_and_renamed_short_names_round_trip() {
    let mut image = ImageWriter::new(super::super::empty_image());
    let mut directory = entry("group".to_owned(), true, 42);
    directory.entry.short_name = "GROUP".to_owned();
    image.insert_member(directory, "group").unwrap();
    for (original, destination) in [
        ("old/same.txt", "group/nested/same.txt"),
        ("old/changed.txt", "group/nested/新.txt"),
        ("other/item.txt", "other/item.txt"),
    ] {
        let mut record = entry(original.to_owned(), false, 0);
        record.entry.short_name = "SOURCE~1.TXT".to_owned();
        image.insert_member(record, destination).unwrap();
    }
    let (bytes, stats) = image.finish(&BTreeMap::new()).unwrap();
    assert_eq!((stats.files, stats.dirs), (3, 3));
    let metadata = burnout_wim::parse_metadata(&bytes).unwrap();
    let items: BTreeMap<_, _> = metadata
        .entries
        .iter()
        .filter(|record| !record.path.is_empty())
        .map(|record| (record.path.as_str(), record))
        .collect();
    assert_eq!(items.len(), 6);
    assert_eq!(items["group"].last_write_time, 42);
    assert_eq!(items["group"].short_name, "GROUP");
    assert!(items["group/nested"].is_directory());
    assert!(items["other"].is_directory());
    assert_eq!(items["group/nested/same.txt"].short_name, "SOURCE~1.TXT");
    assert!(items["group/nested/新.txt"].short_name.is_empty());
    assert_eq!(items["other/item.txt"].short_name, "SOURCE~1.TXT");
}
