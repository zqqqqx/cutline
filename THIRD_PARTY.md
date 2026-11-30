# Sources and licenses

## Essentials (cutline.standard)

- License: MPL-2.0
- Author: Cutline project
- Source: https://github.com/zqqqqx/cutline

## Basic effects (cutline.basis)

- License: CC0-1.0
- Author: Cutline project

## Effects and filters (cutline.effects)

- License: CC0-1.0
- Author: Cutline project
- Source: https://github.com/zqqqqx/cutline

## Animated elements (cutline.elements)

- License: CC0-1.0
- Author: Cutline project
- Source: https://github.com/zqqqqx/cutline

## Emoji (cutline.emoji)

- License: MIT
- Author: Microsoft Corporation
- Source: https://github.com/microsoft/fluentui-emoji

Different details:

- Tears of joy (animated), Rolling on the floor (animated), Heart eyes (animated), Star-struck (animated), Partying face (animated), Cool (animated), Sobbing (animated), Crying (animated), Exploding head (animated), Thinking (animated), Pleading (animated), Screaming in fear (animated), Angry (animated), Skull (animated), Ghost (animated), Melting (animated), Wink (animated), Eye roll (animated), Zany (animated), Smirk (animated), Yawn (animated), Nerd (animated), Money face (animated), Hug (animated), Shushing (animated), Touched (animated), Thumbs up (animated), Thumbs down (animated), Clapping (animated), Folded hands (animated), Raised fist (animated), Flexed biceps (animated), Waving (animated), Victory (animated), Raising hands (animated), Handshake (animated), Heart hands (animated), Fire (animated), 100 points (animated), Red heart (animated), Broken heart (animated), Party popper (animated), Rocket (animated), Eyes (animated), High voltage (animated), Glowing star (animated), Alarm clock (animated), Popping cork (animated): License MIT · Author Microsoft Corporation · Source https://github.com/microsoft/fluentui-emoji-animated

## Sounds for creators (cutline.sounds)

- License: CC0-1.0
- Author: Cutline project
- Source: https://github.com/zqqqqx/cutline

## Transitions (cutline.transitions)

- License: CC0-1.0
- Author: Cutline project

Different details:

- Zoom blur: License MIT · Author rectalogic · Source https://github.com/gl-transitions/gl-transitions/blob/master/transitions/CrossZoom.glsl
- Cube: License MIT · Author gre · Source https://github.com/gl-transitions/gl-transitions/blob/master/transitions/Cube.glsl
- Doorway: License MIT · Author gre · Source https://github.com/gl-transitions/gl-transitions/blob/master/transitions/Doorway.glsl
- Swirl: License MIT · Author Sergey Kosarevsky · Source https://github.com/gl-transitions/gl-transitions/blob/master/transitions/Swirl.glsl
- Ripple: License MIT · Author gre · Source https://github.com/gl-transitions/gl-transitions/blob/master/transitions/Ripple.glsl
- Water drop: License MIT · Author Paweł Płóciennik · Source https://github.com/gl-transitions/gl-transitions/blob/master/transitions/WaterDrop.glsl
- Cross warp: License MIT · Author Eke Péter · Source https://github.com/gl-transitions/gl-transitions/blob/master/transitions/CrossWarp.glsl
- Directional warp: License MIT · Author pschroen · Source https://github.com/gl-transitions/gl-transitions/blob/master/transitions/DirectionalWarp.glsl
- Morph: License MIT · Author paniq · Source https://github.com/gl-transitions/gl-transitions/blob/master/transitions/Morph.glsl
- Kaleidoscope: License MIT · Author nwoeanhinnogaehr · Source https://github.com/gl-transitions/gl-transitions/blob/master/transitions/Kaleidoscope.glsl
- Glitch displace: License MIT · Author Matt DesLauriers · Source https://github.com/gl-transitions/gl-transitions/blob/master/transitions/GlitchDisplace.glsl
- Film burn: License MIT · Author Anastasia Dunbar · Source https://github.com/gl-transitions/gl-transitions/blob/master/transitions/FilmBurn.glsl
- Dreamy zoom: License MIT · Author Zeh Fernando · Source https://github.com/gl-transitions/gl-transitions/blob/master/transitions/DreamyZoom.glsl
- Heart: License MIT · Author gre · Source https://github.com/gl-transitions/gl-transitions/blob/master/transitions/HeartWipe.glsl
- Polka dots: License MIT · Author bobylito · Source https://github.com/gl-transitions/gl-transitions/blob/master/transitions/PolkaDotsCurtain.glsl
- Window slices: License MIT · Author gre · Source https://github.com/gl-transitions/gl-transitions/blob/master/transitions/WindowSlices.glsl
- Mosaic: License MIT · Author Xaychru · Source https://github.com/gl-transitions/gl-transitions/blob/master/transitions/Mosaic.glsl
- Hexagons: License MIT · Author Fernando Kuteken · Source https://github.com/gl-transitions/gl-transitions/blob/master/transitions/Hexagonalize.glsl
- Melt: License MIT · Author 0gust1; Ian McEwan, Ashima Arts · Source https://github.com/gl-transitions/gl-transitions/blob/master/transitions/LuminanceMelt.glsl
- Simple zoom: License MIT · Author 0gust1 · Source https://github.com/gl-transitions/gl-transitions/blob/master/transitions/SimpleZoom.glsl
- Rotate and zoom: License MIT · Author Fernando Kuteken · Source https://github.com/gl-transitions/gl-transitions/blob/master/transitions/RotateScaleFade.glsl

## Bundled programs

These are separate programs and libraries that Cutline starts or loads; they are not part of Cutline's source and keep their own licenses.

- **FFmpeg 8.1** (`ffmpeg/` in the Windows package), "full shared" build by gyan.dev, licensed under the GNU General Public License v3. Unmodified binaries from <https://github.com/GyanD/codexffmpeg/releases/tag/8.1>; source code: <https://ffmpeg.org/download.html> (release 8.1) and the build's own notes at <https://www.gyan.dev/ffmpeg/builds/>.
- **FFmpeg 8.1.3** (`ffmpeg/` in the Linux package), static "linux64-gpl" build `ffmpeg-n8.1.3-36-ge22a4510c9-linux64-gpl-8.1` by BtbN, licensed under the GNU General Public License v3. Unmodified binaries from <https://github.com/BtbN/FFmpeg-Builds/releases> (a copy is kept in this repository's `ci-tools` release); source code: FFmpeg commit `e22a4510c9` on the `release/8.1` branch at <https://git.ffmpeg.org/ffmpeg.git> (also <https://github.com/FFmpeg/FFmpeg>), build scripts at <https://github.com/BtbN/FFmpeg-Builds>.
- **FFmpeg 8.1.2** (`ffmpeg/` in the macOS package), static build for Apple Silicon `1783011502_8.1.2` by Martin Riedl, licensed under the GNU General Public License v3. Unmodified binaries from <https://ffmpeg.martin-riedl.de/>; source code: <https://ffmpeg.org/releases/ffmpeg-8.1.2.tar.xz> (release 8.1.2), build scripts at <https://git.martin-riedl.de/ffmpeg/build-script>. The build's configuration: `--enable-gray --enable-libxml2 --enable-version3 --enable-gpl --enable-openssl --enable-libfreetype --enable-fontconfig --enable-libharfbuzz --enable-libsnappy --enable-libsrt --enable-libvmaf --enable-libass --enable-libklvanc --enable-libzimg --enable-libzvbi --enable-libaom --enable-libdav1d --enable-libopenh264 --enable-libopenjpeg --enable-librav1e --enable-libsvtav1 --enable-libvpx --enable-libvvenc --enable-libwebp --enable-libx264 --enable-libx265 --enable-libmp3lame --enable-libopus --enable-libvorbis --enable-libtheora`.
- **ONNX Runtime 1.31.1** (`onnxruntime.dll` / `libonnxruntime.so` / `libonnxruntime.dylib`), MIT License, <https://github.com/microsoft/onnxruntime>; the macOS library comes from the official NuGet package `Microsoft.ML.OnnxRuntime` 1.31.1.
