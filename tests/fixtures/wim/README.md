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
