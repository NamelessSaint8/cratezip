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

`apfs-multi.dmg` is a compressed GPT/UDZO image containing two Apple APFS
volumes, not two partitions. Created a disposable 2 GiB APFS UDRW image,
attached it to populate the fixture, added a second APFS volume to that image's
container using `diskutil apfs addVolume`, then detached and converted it to
UDZO. The two synthetic volumes have different contents at
`nested/shared.txt`. The second also contains a synthetic Applications
symlink which must be omitted. No mounting is involved in the tests.
