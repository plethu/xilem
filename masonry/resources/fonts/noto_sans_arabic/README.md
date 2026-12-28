# Noto Sans Arabic Subset

A variable font. Has the ligature U+FDFD (﷽), which is about ten ems wide and wider when it is bold, and
a narrow letter.

The subset was created using the commands:

```shell
> fonttools varLib.instancer NotoSansArabic.ttf wdth=100 -o NotoSansArabic-wght.ttf
> fonttools subset NotoSansArabic-wght.ttf --unicodes=FDFD,0627 --layout-features= --no-hinting --name-IDs=0,1,2,13,14 --output-file=NotoSansArabic-Subset.ttf
```

## License

NotoSansArabic-Subset.ttf: Copyright 2022 The Noto Project Authors (<https://github.com/notofonts/arabic>)

Please read the full license text ([OFL.txt](./OFL.txt)) to understand the permissions,
restrictions and requirements for usage, redistribution, and modification.
