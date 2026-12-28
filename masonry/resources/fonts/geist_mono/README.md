# Geist Mono Subset

Has the ligature `--->`, which begins more than an em before its origin, for the bounds of glyphs with
PostScript outlines.

The subset was created using the command:

```shell
> fonttools subset GeistMono-Regular.otf --glyphs=hyphen_hyphen_hyphen_greater.liga --unicodes= --layout-features= --no-hinting --glyph-names --name-IDs=0,1,2,13,14 --output-file=GeistMono-Subset.otf
```

## License

GeistMono-Subset.otf: Copyright 2024 The Geist Project Authors (<https://github.com/vercel/geist-font.git>)

Please read the full license text ([OFL.txt](./OFL.txt)) to understand the permissions,
restrictions and requirements for usage, redistribution, and modification.
