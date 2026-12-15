Apple-generated synthetic HFS+ sparse images, stored in a compressed ZIP
to avoid committing zero padding. No downloaded or user data.

    mkdir -p src/nested
    printf 'CrateZip sparse disk image\n' > src/nested/data.txt
    touch src/empty.txt
    ln -s /Applications src/Applications
    hdiutil create -fs 'HFS+' -layout GPTSPUD -volname CrateZipSparse -srcfolder src -format UDRW base.dmg
    hdiutil convert base.dmg -format UDSP -o fixture.sparseimage
    hdiutil convert base.dmg -format UDSB -o fixture.sparsebundle

The separate APFS ZIP is from the neighboring Apple-generated APFS DMG,
converted with the same UDSP and UDSB commands. It contains only test data.
