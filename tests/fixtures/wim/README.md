# Two-image WIM fixture

`two-images.wim` was generated with wimlib-imagex 1.13.5 on Linux ARM64.
Both images use a file named `same.txt` with different contents and a shared
file large enough to span multiple compressed chunks. The second image is
marked bootable.

```sh
mkdir -p first/empty second
printf 'first\n' > first/same.txt
printf 'second\n' > second/same.txt
printf 'remove\n' > second/remove.txt
python3 -c "import sys; sys.stdout.write('shared compressed payload\\n' * 4096)" > first/shared.txt
cp first/shared.txt second/shared.txt
wimlib-imagex capture first two-images.wim 'First image' 'First description' --compress=LZX
wimlib-imagex append second two-images.wim 'Second image' 'Second description' --boot
wimlib-imagex verify two-images.wim
```

`extended.wim` was generated with wimlib-imagex 1.13.5. It includes a
two-name hard link, a relative symbolic link, Unix metadata and a WIM
integrity table.

```sh
mkdir unix-extended
printf 'shared file content\n' > unix-extended/regular.txt
ln unix-extended/regular.txt unix-extended/alias.txt
ln -s regular.txt unix-extended/link.txt
printf 'separate content\n' > unix-extended/replace.txt
chmod 740 unix-extended/regular.txt
TZ=UTC touch -t 202501020804 unix-extended/regular.txt
wimlib-imagex capture unix-extended extended.wim 'Extended metadata' --compress=LZX --check --unix-data
wimlib-imagex verify extended.wim
```

`absolute-fixed.wim` and `absolute-unfixed.wim` capture the same absolute
symbolic link with wimlib-imagex 1.13.5 on Linux ARM64. The former records a
reparse fixup so the link can resolve inside a different extraction directory.

```sh
mkdir -p absolute-source/dir
printf 'absolute link payload\n' > absolute-source/dir/data.txt
ln -s "$PWD/absolute-source/dir/data.txt" absolute-source/absolute.txt
wimlib-imagex capture absolute-source absolute-fixed.wim --compress=none --rpfix
wimlib-imagex capture absolute-source absolute-unfixed.wim --compress=none --norpfix
```
