# Synthetic RAR fixtures

The original synthetic RAR5 fixtures were generated with RARLab
RAR 7.30 on macOS ARM64. The comparator binary is not bundled. The fixture-only
passphrase is public and is not used for any real archive.

- `solid.rar`: default RAR5, solid, compression level 3.
- `data-encrypted.rar`: level 3, password protection for file data only.
- `headers-encrypted.rar`: level 3, password protection for names and data.
- `numbered.part1.rar` through `numbered.part5.rar`: stored, encrypted, 1,500-byte
  physical volume size. The latter parts have their own RAR headers; they aren't
  a byte split. Input is 5,500 bytes from Python's seeded Mersenne Twister.
- `duplicate-names.rar`: two stored members with identical names and different
  32-byte contents, constructed with valid RAR5 headers and independently verified
  with 7-Zip 26.06. Extraction must reject the duplicate before publication.

The two text inputs are the ASCII strings `CrateZip synthetic archive fixture\n`
repeated 100 times and `CrateZip synthetic archive data\n` repeated 110 times.
For the numbered set, the exact expected bytes are pinned by SHA-256 in the test.
