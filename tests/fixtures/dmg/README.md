# Synthetic Apple disk-image fixtures

Created using Apple's macOS `hdiutil`. No downloaded apps, system files or
user data are included. GPT was selected explicitly and independently
confirmed with `hdiutil imageinfo`. These small fixtures are checked into the
repo so the same bytes run on non-Mac test hosts, without Apple tooling.

```sh
mkdir -p src/nested
printf 'CrateZip disk image\n' > src/nested/data.txt
: > src/empty.txt
ln -s /Applications src/Applications
hdiutil create -fs 'HFS+' -layout GPTSPUD -volname CrateZipFixture \
    -srcfolder src -format UDZO fixture.dmg
printf 'CrateZip APFS test\n' > src/nested/data.txt
hdiutil create -fs APFS -layout GPTSPUD -volname CrateZipAPFS \
    -size 128m -srcfolder src -format UDZO apfs.dmg
```

`fixture.dmg` exercises Apple UDIF/zlib + GPT + HFS+ with one nested file,
one empty file and an absolute symlink that extraction must report and omit.
`apfs.dmg` exercises the same behavior on a single Apple APFS volume.
