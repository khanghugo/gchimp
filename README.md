# gchimp

**One application for the small GoldSrc mapping jobs that usually need separate utilities.**

If you map for GoldSrc, gchimp brings tools for models, textures, skyboxes, WAD files, and map conversion together in one place, with both a graphical interface and a command-line interface. Use it to, for example, convert Source models to GoldSrc (S2G), combine multiple models inside Hammer into one model (JoinMDL), convert a `.map` into a `.mdl` (Map2Mdl), create a skybox model from images (SkyMod), edit WAD files (Waddy), tile textures (TexTile), or work with baked-light models (BLBH). See [Features](#features) for the full list, including `.res` generation, a GoldSrc `.mdl` decompiler, and a `.wav` looper.

## Quick start

- **Try it in your browser:** [gchimp-web](https://gchimp.rs/) is a mini version of the native application.
- **Use the full app:** Download it from the [Release](https://github.com/khanghugo/gchimp/releases) page — it usually works out of the box. See [Installation](#installation) for details.
- **Build from source:** Run `cargo run --release --package gchimp-native`. See [Building](#building) for details.

A collection of various GoldSrc mapping tools with both graphical and command line interface

![collage](./docs/gchimp_collage.png)

**You can check gchimp-web, a mini version of native application at your convenience, here [https://gchimp.rs/](https://gchimp.rs/)**

![default](./docs/gchimp.gif)

## Installation

Head to [Release](https://github.com/khanghugo/gchimp/releases) page to download the app or latest [Actions](https://github.com/khanghugo/gchimp/actions) commits.

Usually it would just work out of the box. If there is any problem, try starting the binary through terminal and you will see the program output to better diagnose the issue.

## Features

- [BLBH: Makes baked light models accessible](https://github.com/khanghugo/gchimp/wiki/BLBH)

- [JoinMDL: Combines multiple models inside Hammer into ONE model](https://github.com/khanghugo/gchimp/wiki/JoinMDL)

- [S2G: Source to GoldSrc model converter](https://github.com/khanghugo/gchimp/wiki/S2G)

- [SkyMod: Creates skybox model out of images](https://github.com/khanghugo/gchimp/wiki/SkyMod)

- [TexTile: Tiles your texture and some more](https://github.com/khanghugo/gchimp/wiki/TexTile)

- [Waddy: A simple WAD editor](https://github.com/khanghugo/gchimp/wiki/Waddy)

- [Map2Mdl: Converts .map into .mdl with ease](https://github.com/khanghugo/gchimp/wiki/Map2Mdl)

- [Command line interface: Some other features that don't deserve GUI treatment (or do deserve CLI treatment)](https://github.com/khanghugo/gchimp/wiki/Command%E2%80%90line-interface)

- [Miscallenous stuffs](https://github.com/khanghugo/gchimp/wiki/Misc)
  - `.res` generation and map files archiver
  - GoldSrc `.mdl` decompiler
  - `.wav` looper
  - And some other random thinngs

### Planned features

- [ ] Radiosity compiler. This will take a while.

## Building

To build native egui application, do

```sh
cargo build --package gchimp-native
```

To run native egui application, do

```sh
cargo run --release --package gchimp-native
```

## Deploying to the web

You can deploy gchimp to the web. The features are limited at the moment

Refer to [GCHIMP-WEB-README.md](./gchimp-web/www/README.md)
