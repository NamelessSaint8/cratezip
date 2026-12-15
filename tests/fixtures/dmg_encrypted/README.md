# Synthetic Apple encrcdsa fixtures

Created by Apple hdiutil with UDZO compression and GPT/HFS+.
They contain one regular synthetic file and an Applications symlink. Both use
the public, fixture-only password `fixture-only-password`.

```sh
mkdir -p src/nested
printf 'CrateZip encrypted image\n' > src/nested/data.txt
ln -s /Applications src/Applications
for n in 128 256; do
  printf '%s\0' fixture-only-password |
    hdiutil create -fs HFS+ -layout GPTSPUD -volname CrateZipEncrypted \
       -srcfolder src -format UDZO -encryption AES-$n -stdinpass aes$n.dmg
done
```

The APFS AES-256 fixture uses the same password, GPT and UDZO, with
`-fs APFS -size 128m` and the synthetic tree from the APFS DMG fixture.
