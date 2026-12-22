# 第三方组件与许可说明

本项目的 [MIT 许可证](LICENSE) 适用于项目自身代码。下列组件各自保留原有版权及授权条件。本文按 v1.1.0 的依赖记录整理，包含构建工具，不代表每个条目都随安装包分发。

## TeamSpeak 与运行环境

- TS3 Bridge 编译使用 TeamSpeak Systems GmbH 的 [TeamSpeak 3 Client Plugin SDK API 26](https://github.com/teamspeak/ts3client-pluginsdk/tree/b2f4b8e574d13c584ba8cae0c5ab6e1a0c3048e6)。版权声明见[上游说明](https://github.com/teamspeak/ts3client-pluginsdk/blob/b2f4b8e574d13c584ba8cae0c5ab6e1a0c3048e6/README.md)。固定版本与校验值见 [CMake 配置](ts3-plugin/CMakeLists.txt)。
- 桌面界面使用 [Microsoft Edge WebView2](https://developer.microsoft.com/microsoft-edge/webview2/)。安装程序使用 [NSIS](https://nsis.sourceforge.io/License) 构建。

## 前端组件

版本见 [pnpm 锁文件](pnpm-lock.yaml)。以下文本取自对应版本的本地许可文件。

### React / React DOM 19.3.1

MIT

```text
MIT License

Copyright (c) Meta Platforms, Inc. and affiliates.

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

### Lucide React 1.94.0

ISC

```text
ISC License

Copyright (c) 2026 Lucide Icons and Contributors

Permission to use, copy, modify, and/or distribute this software for any
purpose with or without fee is hereby granted, provided that the above
copyright notice and this permission notice appear in all copies.

THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES
WITH REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF
MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR
ANY SPECIAL, DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES
WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN AN
ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF
OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THIS SOFTWARE.

---

The following Lucide icons are derived from the Feather project:

airplay, alert-circle, alert-octagon, alert-triangle, aperture, arrow-down-circle, arrow-down-left, arrow-down-right, arrow-down, arrow-left-circle, arrow-left, arrow-right-circle, arrow-right, arrow-up-circle, arrow-up-left, arrow-up-right, arrow-up, at-sign, calendar, cast, check, chevron-down, chevron-left, chevron-right, chevron-up, chevrons-down, chevrons-left, chevrons-right, chevrons-up, circle, clipboard, clock, code, columns, command, compass, corner-down-left, corner-down-right, corner-left-down, corner-left-up, corner-right-down, corner-right-up, corner-up-left, corner-up-right, crosshair, database, divide-circle, divide-square, dollar-sign, download, external-link, feather, frown, hash, headphones, help-circle, info, italic, key, layout, life-buoy, link-2, link, loader, lock, log-in, log-out, maximize, meh, minimize, minimize-2, minus-circle, minus-square, minus, monitor, moon, more-horizontal, more-vertical, move, music, navigation-2, navigation, octagon, pause-circle, percent, plus-circle, plus-square, plus, power, radio, rss, search, server, share, shopping-bag, sidebar, smartphone, smile, square, table-2, tablet, target, terminal, trash-2, trash, triangle, tv, type, upload, x-circle, x-octagon, x-square, x, zoom-in, zoom-out

The MIT License (MIT) (for the icons listed above)

Copyright (c) 2013-present Cole Bemis

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

### Tauri JavaScript API 2.13.0

Apache-2.0 OR MIT

```text
MIT License

Copyright (c) 2017 - Present Tauri Apps Contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

### Tailwind CSS 4.3.5

MIT

```text
MIT License

Copyright (c) Tailwind Labs, Inc.

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Rust 依赖索引

依据 [Cargo.lock](src-tauri/Cargo.lock) 和 Windows x64 MSVC 目标的 Cargo 元数据生成。点击包名可查看对应版本的上游源码及许可文件。表中保留包作者声明的许可表达式，具体版权声明和附加条款请查阅各包原文。

<details>
<summary>展开 Windows 构建依赖与运行依赖</summary>

| 包 | 版本 | 许可声明 |
| --- | --- | --- |
| [adler2](https://docs.rs/crate/adler2/2.0.1/source/) | 2.0.1 | 0BSD OR MIT OR Apache-2.0 |
| [aho-corasick](https://docs.rs/crate/aho-corasick/1.1.5/source/) | 1.1.5 | Unlicense OR MIT |
| [alloc-no-stdlib](https://docs.rs/crate/alloc-no-stdlib/3.0.0/source/) | 3.0.0 | BSD-3-Clause |
| [alloc-stdlib](https://docs.rs/crate/alloc-stdlib/0.3.0/source/) | 0.3.0 | BSD-3-Clause |
| [anyhow](https://docs.rs/crate/anyhow/1.0.105/source/) | 1.0.105 | MIT OR Apache-2.0 |
| [atomic-waker](https://docs.rs/crate/atomic-waker/1.1.2/source/) | 1.1.2 | Apache-2.0 OR MIT |
| [autocfg](https://docs.rs/crate/autocfg/1.5.2/source/) | 1.5.2 | Apache-2.0 OR MIT |
| [base64](https://docs.rs/crate/base64/0.23.1/source/) | 0.23.1 | MIT OR Apache-2.0 |
| [bit-set](https://docs.rs/crate/bit-set/0.11.1/source/) | 0.11.1 | Apache-2.0 OR MIT |
| [bit-vec](https://docs.rs/crate/bit-vec/0.10.2/source/) | 0.10.2 | Apache-2.0 OR MIT |
| [bitflags](https://docs.rs/crate/bitflags/2.13.2/source/) | 2.13.2 | MIT OR Apache-2.0 |
| [block-buffer](https://docs.rs/crate/block-buffer/0.10.4/source/) | 0.10.4 | MIT OR Apache-2.0 |
| [block-buffer](https://docs.rs/crate/block-buffer/0.12.2/source/) | 0.12.2 | MIT OR Apache-2.0 |
| [brotli](https://docs.rs/crate/brotli/9.1.6/source/) | 9.1.6 | BSD-3-Clause AND MIT |
| [brotli-decompressor](https://docs.rs/crate/brotli-decompressor/6.4.2/source/) | 6.4.2 | BSD-3-Clause/MIT |
| [bytemuck](https://docs.rs/crate/bytemuck/1.25.2/source/) | 1.25.2 | Zlib OR Apache-2.0 OR MIT |
| [byteorder](https://docs.rs/crate/byteorder/1.5.1/source/) | 1.5.1 | Unlicense OR MIT |
| [byteorder-lite](https://docs.rs/crate/byteorder-lite/0.1.0/source/) | 0.1.0 | Unlicense OR MIT |
| [bytes](https://docs.rs/crate/bytes/1.12.2/source/) | 1.12.2 | MIT |
| [camino](https://docs.rs/crate/camino/1.2.6/source/) | 1.2.6 | MIT OR Apache-2.0 |
| [cargo-platform](https://docs.rs/crate/cargo-platform/0.3.3/source/) | 0.3.3 | MIT OR Apache-2.0 |
| [cargo_metadata](https://docs.rs/crate/cargo_metadata/0.23.1/source/) | 0.23.1 | MIT |
| [cargo_toml](https://docs.rs/crate/cargo_toml/1.0.1/source/) | 1.0.1 | Apache-2.0 OR MIT |
| [cc](https://docs.rs/crate/cc/1.14.0/source/) | 1.14.0 | MIT OR Apache-2.0 |
| [cfb](https://docs.rs/crate/cfb/0.14.0/source/) | 0.14.0 | MIT |
| [cfg-if](https://docs.rs/crate/cfg-if/1.0.5/source/) | 1.0.5 | MIT OR Apache-2.0 |
| [color_quant](https://docs.rs/crate/color_quant/1.1.0/source/) | 1.1.0 | MIT |
| [const-oid](https://docs.rs/crate/const-oid/0.10.3/source/) | 0.10.3 | Apache-2.0 OR MIT |
| [cookie](https://docs.rs/crate/cookie/0.18.4/source/) | 0.18.4 | MIT OR Apache-2.0 |
| [cpufeatures](https://docs.rs/crate/cpufeatures/0.2.17/source/) | 0.2.17 | MIT OR Apache-2.0 |
| [cpufeatures](https://docs.rs/crate/cpufeatures/0.3.2/source/) | 0.3.2 | MIT OR Apache-2.0 |
| [crc32fast](https://docs.rs/crate/crc32fast/1.5.6/source/) | 1.5.6 | MIT OR Apache-2.0 |
| [crossbeam-channel](https://docs.rs/crate/crossbeam-channel/0.5.17/source/) | 0.5.17 | MIT OR Apache-2.0 |
| [crossbeam-utils](https://docs.rs/crate/crossbeam-utils/0.8.23/source/) | 0.8.23 | MIT OR Apache-2.0 |
| [crypto-common](https://docs.rs/crate/crypto-common/0.1.7/source/) | 0.1.7 | MIT OR Apache-2.0 |
| [crypto-common](https://docs.rs/crate/crypto-common/0.2.2/source/) | 0.2.2 | MIT OR Apache-2.0 |
| [cssparser](https://docs.rs/crate/cssparser/0.38.0/source/) | 0.38.0 | MPL-2.0 |
| [cssparser-macros](https://docs.rs/crate/cssparser-macros/0.7.1/source/) | 0.7.1 | MPL-2.0 |
| [ctor](https://docs.rs/crate/ctor/1.0.15/source/) | 1.0.15 | Apache-2.0 OR MIT |
| [darling](https://docs.rs/crate/darling/0.24.1/source/) | 0.24.1 | MIT |
| [darling_core](https://docs.rs/crate/darling_core/0.24.1/source/) | 0.24.1 | MIT |
| [darling_macro](https://docs.rs/crate/darling_macro/0.24.1/source/) | 0.24.1 | MIT |
| [data-encoding](https://docs.rs/crate/data-encoding/2.11.1/source/) | 2.11.1 | MIT |
| [deranged](https://docs.rs/crate/deranged/0.5.9/source/) | 0.5.9 | MIT OR Apache-2.0 |
| [derive_more](https://docs.rs/crate/derive_more/2.1.1/source/) | 2.1.1 | MIT |
| [derive_more-impl](https://docs.rs/crate/derive_more-impl/2.1.1/source/) | 2.1.1 | MIT |
| [digest](https://docs.rs/crate/digest/0.10.7/source/) | 0.10.7 | MIT OR Apache-2.0 |
| [digest](https://docs.rs/crate/digest/0.11.3/source/) | 0.11.3 | MIT OR Apache-2.0 |
| [dirs](https://docs.rs/crate/dirs/7.0.0/source/) | 7.0.0 | MIT OR Apache-2.0 |
| [dirs-sys](https://docs.rs/crate/dirs-sys/0.5.0/source/) | 0.5.0 | MIT OR Apache-2.0 |
| [displaydoc](https://docs.rs/crate/displaydoc/0.2.7/source/) | 0.2.7 | MIT OR Apache-2.0 |
| [dom_query](https://docs.rs/crate/dom_query/0.30.0/source/) | 0.30.0 | MIT |
| [dpi](https://docs.rs/crate/dpi/0.1.2/source/) | 0.1.2 | Apache-2.0 AND MIT |
| [dtoa](https://docs.rs/crate/dtoa/1.0.11/source/) | 1.0.11 | MIT OR Apache-2.0 |
| [dtoa-short](https://docs.rs/crate/dtoa-short/0.3.5/source/) | 0.3.5 | MPL-2.0 |
| [dunce](https://docs.rs/crate/dunce/1.0.5/source/) | 1.0.5 | CC0-1.0 OR MIT-0 OR Apache-2.0 |
| [dyn-clone](https://docs.rs/crate/dyn-clone/1.0.20/source/) | 1.0.20 | MIT OR Apache-2.0 |
| [embed-resource](https://docs.rs/crate/embed-resource/3.0.12/source/) | 3.0.12 | MIT |
| [equivalent](https://docs.rs/crate/equivalent/1.0.3/source/) | 1.0.3 | Apache-2.0 OR MIT |
| [erased-serde](https://docs.rs/crate/erased-serde/0.4.12/source/) | 0.4.12 | MIT OR Apache-2.0 |
| [fastrand](https://docs.rs/crate/fastrand/2.5.0/source/) | 2.5.0 | Apache-2.0 OR MIT |
| [fdeflate](https://docs.rs/crate/fdeflate/0.3.7/source/) | 0.3.7 | MIT OR Apache-2.0 |
| [find-msvc-tools](https://docs.rs/crate/find-msvc-tools/0.1.18/source/) | 0.1.18 | MIT OR Apache-2.0 |
| [flate2](https://docs.rs/crate/flate2/1.1.11/source/) | 1.1.11 | MIT OR Apache-2.0 |
| [fnv](https://docs.rs/crate/fnv/1.0.7/source/) | 1.0.7 | Apache-2.0 / MIT |
| [foldhash](https://docs.rs/crate/foldhash/0.2.0/source/) | 0.2.0 | Zlib |
| [form_urlencoded](https://docs.rs/crate/form_urlencoded/1.2.3/source/) | 1.2.3 | MIT OR Apache-2.0 |
| [futures-channel](https://docs.rs/crate/futures-channel/0.3.34/source/) | 0.3.34 | MIT OR Apache-2.0 |
| [futures-core](https://docs.rs/crate/futures-core/0.3.34/source/) | 0.3.34 | MIT OR Apache-2.0 |
| [futures-io](https://docs.rs/crate/futures-io/0.3.34/source/) | 0.3.34 | MIT OR Apache-2.0 |
| [futures-macro](https://docs.rs/crate/futures-macro/0.3.34/source/) | 0.3.34 | MIT OR Apache-2.0 |
| [futures-sink](https://docs.rs/crate/futures-sink/0.3.34/source/) | 0.3.34 | MIT OR Apache-2.0 |
| [futures-task](https://docs.rs/crate/futures-task/0.3.34/source/) | 0.3.34 | MIT OR Apache-2.0 |
| [futures-util](https://docs.rs/crate/futures-util/0.3.34/source/) | 0.3.34 | MIT OR Apache-2.0 |
| [generic-array](https://docs.rs/crate/generic-array/0.14.7/source/) | 0.14.7 | MIT |
| [getrandom](https://docs.rs/crate/getrandom/0.3.4/source/) | 0.3.4 | MIT OR Apache-2.0 |
| [getrandom](https://docs.rs/crate/getrandom/0.4.4/source/) | 0.4.4 | MIT OR Apache-2.0 |
| [gif](https://docs.rs/crate/gif/0.14.2/source/) | 0.14.2 | MIT OR Apache-2.0 |
| [glob](https://docs.rs/crate/glob/0.3.4/source/) | 0.3.4 | MIT OR Apache-2.0 |
| [hashbrown](https://docs.rs/crate/hashbrown/0.17.2/source/) | 0.17.2 | MIT OR Apache-2.0 |
| [heck](https://docs.rs/crate/heck/0.5.0/source/) | 0.5.0 | MIT OR Apache-2.0 |
| [html5ever](https://docs.rs/crate/html5ever/0.40.1/source/) | 0.40.1 | MIT OR Apache-2.0 |
| [http](https://docs.rs/crate/http/1.6.0/source/) | 1.6.0 | MIT OR Apache-2.0 |
| [http-body](https://docs.rs/crate/http-body/1.1.0/source/) | 1.1.0 | MIT |
| [http-body-util](https://docs.rs/crate/http-body-util/0.1.5/source/) | 0.1.5 | MIT |
| [httparse](https://docs.rs/crate/httparse/1.10.1/source/) | 1.10.1 | MIT OR Apache-2.0 |
| [hybrid-array](https://docs.rs/crate/hybrid-array/0.4.16/source/) | 0.4.16 | MIT OR Apache-2.0 |
| [hyper](https://docs.rs/crate/hyper/1.13.1/source/) | 1.13.1 | MIT |
| [hyper-tls](https://docs.rs/crate/hyper-tls/0.6.0/source/) | 0.6.0 | MIT/Apache-2.0 |
| [hyper-util](https://docs.rs/crate/hyper-util/0.1.22/source/) | 0.1.22 | MIT |
| [ico](https://docs.rs/crate/ico/0.6.0/source/) | 0.6.0 | MIT |
| [icu_collections](https://docs.rs/crate/icu_collections/2.4.0/source/) | 2.4.0 | Unicode-3.0 |
| [icu_locale_core](https://docs.rs/crate/icu_locale_core/2.4.0/source/) | 2.4.0 | Unicode-3.0 |
| [icu_normalizer](https://docs.rs/crate/icu_normalizer/2.4.0/source/) | 2.4.0 | Unicode-3.0 |
| [icu_normalizer_data](https://docs.rs/crate/icu_normalizer_data/2.4.0/source/) | 2.4.0 | Unicode-3.0 |
| [icu_properties](https://docs.rs/crate/icu_properties/2.4.0/source/) | 2.4.0 | Unicode-3.0 |
| [icu_properties_data](https://docs.rs/crate/icu_properties_data/2.4.0/source/) | 2.4.0 | Unicode-3.0 |
| [icu_provider](https://docs.rs/crate/icu_provider/2.4.0/source/) | 2.4.0 | Unicode-3.0 |
| [ident_case](https://docs.rs/crate/ident_case/1.0.1/source/) | 1.0.1 | MIT/Apache-2.0 |
| [idna](https://docs.rs/crate/idna/1.1.0/source/) | 1.1.0 | MIT OR Apache-2.0 |
| [idna_adapter](https://docs.rs/crate/idna_adapter/1.2.2/source/) | 1.2.2 | Apache-2.0 OR MIT |
| [image](https://docs.rs/crate/image/0.25.10/source/) | 0.25.10 | MIT OR Apache-2.0 |
| [image-webp](https://docs.rs/crate/image-webp/0.2.4/source/) | 0.2.4 | MIT OR Apache-2.0 |
| [indexmap](https://docs.rs/crate/indexmap/2.15.0/source/) | 2.15.0 | Apache-2.0 OR MIT |
| [infer](https://docs.rs/crate/infer/0.22.0/source/) | 0.22.0 | MIT |
| [ipnet](https://docs.rs/crate/ipnet/2.12.3/source/) | 2.12.3 | MIT OR Apache-2.0 |
| [itoa](https://docs.rs/crate/itoa/1.0.19/source/) | 1.0.19 | MIT OR Apache-2.0 |
| [json-patch](https://docs.rs/crate/json-patch/5.0.0/source/) | 5.0.0 | MIT/Apache-2.0 |
| [jsonptr](https://docs.rs/crate/jsonptr/0.8.2/source/) | 0.8.2 | MIT OR Apache-2.0 |
| [keyboard-types](https://docs.rs/crate/keyboard-types/0.8.3/source/) | 0.8.3 | MIT OR Apache-2.0 |
| [lazy_static](https://docs.rs/crate/lazy_static/1.5.1/source/) | 1.5.1 | MIT OR Apache-2.0 |
| [libc](https://docs.rs/crate/libc/0.2.191/source/) | 0.2.191 | MIT OR Apache-2.0 |
| [litemap](https://docs.rs/crate/litemap/0.8.3/source/) | 0.8.3 | Unicode-3.0 |
| [lock_api](https://docs.rs/crate/lock_api/0.4.14/source/) | 0.4.14 | MIT OR Apache-2.0 |
| [log](https://docs.rs/crate/log/0.4.35/source/) | 0.4.35 | MIT OR Apache-2.0 |
| [markup5ever](https://docs.rs/crate/markup5ever/0.40.0/source/) | 0.40.0 | MIT OR Apache-2.0 |
| [md-5](https://docs.rs/crate/md-5/0.11.0/source/) | 0.11.0 | MIT OR Apache-2.0 |
| [memchr](https://docs.rs/crate/memchr/2.8.4/source/) | 2.8.4 | Unlicense OR MIT |
| [mime](https://docs.rs/crate/mime/0.3.18/source/) | 0.3.18 | MIT OR Apache-2.0 |
| [miniz_oxide](https://docs.rs/crate/miniz_oxide/0.8.9/source/) | 0.8.9 | MIT OR Zlib OR Apache-2.0 |
| [miniz_oxide](https://docs.rs/crate/miniz_oxide/0.9.1/source/) | 0.9.1 | MIT OR Zlib OR Apache-2.0 |
| [mio](https://docs.rs/crate/mio/1.2.6/source/) | 1.2.6 | MIT |
| [moxcms](https://docs.rs/crate/moxcms/0.8.1/source/) | 0.8.1 | BSD-3-Clause OR Apache-2.0 |
| [muda](https://docs.rs/crate/muda/0.22.3/source/) | 0.22.3 | Apache-2.0 OR MIT |
| [native-tls](https://docs.rs/crate/native-tls/0.2.18/source/) | 0.2.18 | MIT OR Apache-2.0 |
| [new_debug_unreachable](https://docs.rs/crate/new_debug_unreachable/1.0.6/source/) | 1.0.6 | MIT |
| [nu-ansi-term](https://docs.rs/crate/nu-ansi-term/0.50.3/source/) | 0.50.3 | MIT |
| [num-conv](https://docs.rs/crate/num-conv/0.2.2/source/) | 0.2.2 | MIT OR Apache-2.0 |
| [num-traits](https://docs.rs/crate/num-traits/0.2.19/source/) | 0.2.19 | MIT OR Apache-2.0 |
| [once_cell](https://docs.rs/crate/once_cell/1.21.4/source/) | 1.21.4 | MIT OR Apache-2.0 |
| [option-ext](https://docs.rs/crate/option-ext/0.2.0/source/) | 0.2.0 | MPL-2.0 |
| [parking_lot](https://docs.rs/crate/parking_lot/0.12.5/source/) | 0.12.5 | MIT OR Apache-2.0 |
| [parking_lot_core](https://docs.rs/crate/parking_lot_core/0.9.12/source/) | 0.9.12 | MIT OR Apache-2.0 |
| [percent-encoding](https://docs.rs/crate/percent-encoding/2.3.2/source/) | 2.3.2 | MIT OR Apache-2.0 |
| [phf](https://docs.rs/crate/phf/0.14.0/source/) | 0.14.0 | MIT |
| [phf_codegen](https://docs.rs/crate/phf_codegen/0.14.0/source/) | 0.14.0 | MIT |
| [phf_generator](https://docs.rs/crate/phf_generator/0.14.0/source/) | 0.14.0 | MIT |
| [phf_macros](https://docs.rs/crate/phf_macros/0.14.0/source/) | 0.14.0 | MIT |
| [phf_shared](https://docs.rs/crate/phf_shared/0.14.0/source/) | 0.14.0 | MIT |
| [pin-project-lite](https://docs.rs/crate/pin-project-lite/0.2.19/source/) | 0.2.19 | Apache-2.0 OR MIT |
| [plist](https://docs.rs/crate/plist/1.10.5/source/) | 1.10.5 | MIT |
| [png](https://docs.rs/crate/png/0.18.1/source/) | 0.18.1 | MIT OR Apache-2.0 |
| [potential_utf](https://docs.rs/crate/potential_utf/0.1.6/source/) | 0.1.6 | Unicode-3.0 |
| [powerfmt](https://docs.rs/crate/powerfmt/0.2.1/source/) | 0.2.1 | MIT OR Apache-2.0 |
| [ppv-lite86](https://docs.rs/crate/ppv-lite86/0.2.21/source/) | 0.2.21 | MIT OR Apache-2.0 |
| [precomputed-hash](https://docs.rs/crate/precomputed-hash/0.1.1/source/) | 0.1.1 | MIT |
| [proc-macro2](https://docs.rs/crate/proc-macro2/1.0.107/source/) | 1.0.107 | MIT OR Apache-2.0 |
| [pxfm](https://docs.rs/crate/pxfm/0.1.30/source/) | 0.1.30 | BSD-3-Clause OR Apache-2.0 |
| [quick-error](https://docs.rs/crate/quick-error/2.0.1/source/) | 2.0.1 | MIT/Apache-2.0 |
| [quick-xml](https://docs.rs/crate/quick-xml/0.42.0/source/) | 0.42.0 | MIT |
| [quote](https://docs.rs/crate/quote/1.0.47/source/) | 1.0.47 | MIT OR Apache-2.0 |
| [rand](https://docs.rs/crate/rand/0.9.5/source/) | 0.9.5 | MIT OR Apache-2.0 |
| [rand_chacha](https://docs.rs/crate/rand_chacha/0.9.0/source/) | 0.9.0 | MIT OR Apache-2.0 |
| [rand_core](https://docs.rs/crate/rand_core/0.9.5/source/) | 0.9.5 | MIT OR Apache-2.0 |
| [raw-window-handle](https://docs.rs/crate/raw-window-handle/0.6.2/source/) | 0.6.2 | MIT OR Apache-2.0 OR Zlib |
| [regex](https://docs.rs/crate/regex/1.13.2/source/) | 1.13.2 | MIT OR Apache-2.0 |
| [regex-automata](https://docs.rs/crate/regex-automata/0.4.19/source/) | 0.4.19 | MIT OR Apache-2.0 |
| [regex-syntax](https://docs.rs/crate/regex-syntax/0.8.12/source/) | 0.8.12 | MIT OR Apache-2.0 |
| [reqwest](https://docs.rs/crate/reqwest/0.13.5/source/) | 0.13.5 | MIT OR Apache-2.0 |
| [rustc-hash](https://docs.rs/crate/rustc-hash/2.1.5/source/) | 2.1.5 | Apache-2.0 OR MIT |
| [rustc_version](https://docs.rs/crate/rustc_version/0.4.1/source/) | 0.4.1 | MIT OR Apache-2.0 |
| [rustls-pki-types](https://docs.rs/crate/rustls-pki-types/1.16.0/source/) | 1.16.0 | MIT OR Apache-2.0 |
| [same-file](https://docs.rs/crate/same-file/1.0.6/source/) | 1.0.6 | Unlicense/MIT |
| [schannel](https://docs.rs/crate/schannel/0.1.31/source/) | 0.1.31 | MIT |
| [schemars](https://docs.rs/crate/schemars/0.8.22/source/) | 0.8.22 | MIT |
| [schemars_derive](https://docs.rs/crate/schemars_derive/0.8.22/source/) | 0.8.22 | MIT |
| [scopeguard](https://docs.rs/crate/scopeguard/1.2.0/source/) | 1.2.0 | MIT OR Apache-2.0 |
| [selectors](https://docs.rs/crate/selectors/0.41.0/source/) | 0.41.0 | MPL-2.0 |
| [semver](https://docs.rs/crate/semver/1.0.28/source/) | 1.0.28 | MIT OR Apache-2.0 |
| [serde](https://docs.rs/crate/serde/1.0.230/source/) | 1.0.230 | MIT OR Apache-2.0 |
| [serde-untagged](https://docs.rs/crate/serde-untagged/0.1.9/source/) | 0.1.9 | MIT OR Apache-2.0 |
| [serde_core](https://docs.rs/crate/serde_core/1.0.230/source/) | 1.0.230 | MIT OR Apache-2.0 |
| [serde_derive](https://docs.rs/crate/serde_derive/1.0.230/source/) | 1.0.230 | MIT OR Apache-2.0 |
| [serde_derive_internals](https://docs.rs/crate/serde_derive_internals/0.29.1/source/) | 0.29.1 | MIT OR Apache-2.0 |
| [serde_json](https://docs.rs/crate/serde_json/1.0.157/source/) | 1.0.157 | MIT OR Apache-2.0 |
| [serde_repr](https://docs.rs/crate/serde_repr/0.1.21/source/) | 0.1.21 | MIT OR Apache-2.0 |
| [serde_spanned](https://docs.rs/crate/serde_spanned/1.1.3/source/) | 1.1.3 | MIT OR Apache-2.0 |
| [serde_with](https://docs.rs/crate/serde_with/3.25.0/source/) | 3.25.0 | MIT OR Apache-2.0 |
| [serde_with_macros](https://docs.rs/crate/serde_with_macros/3.25.0/source/) | 3.25.0 | MIT OR Apache-2.0 |
| [serialize-to-javascript](https://docs.rs/crate/serialize-to-javascript/0.1.2/source/) | 0.1.2 | MIT OR Apache-2.0 |
| [serialize-to-javascript-impl](https://docs.rs/crate/serialize-to-javascript-impl/0.1.2/source/) | 0.1.2 | MIT OR Apache-2.0 |
| [servo_arc](https://docs.rs/crate/servo_arc/0.5.0/source/) | 0.5.0 | MIT OR Apache-2.0 |
| [sha1](https://docs.rs/crate/sha1/0.10.7/source/) | 0.10.7 | MIT OR Apache-2.0 |
| [sha2](https://docs.rs/crate/sha2/0.11.3/source/) | 0.11.3 | MIT OR Apache-2.0 |
| [sharded-slab](https://docs.rs/crate/sharded-slab/0.1.7/source/) | 0.1.7 | MIT |
| [shlex](https://docs.rs/crate/shlex/2.0.1/source/) | 2.0.1 | MIT OR Apache-2.0 |
| [simd-adler32](https://docs.rs/crate/simd-adler32/0.3.10/source/) | 0.3.10 | MIT |
| [siphasher](https://docs.rs/crate/siphasher/1.0.5/source/) | 1.0.5 | MIT OR Apache-2.0 |
| [slab](https://docs.rs/crate/slab/0.4.12/source/) | 0.4.12 | MIT |
| [smallvec](https://docs.rs/crate/smallvec/1.16.6/source/) | 1.16.6 | MIT OR Apache-2.0 |
| [socket2](https://docs.rs/crate/socket2/0.6.7/source/) | 0.6.7 | MIT OR Apache-2.0 |
| [stable_deref_trait](https://docs.rs/crate/stable_deref_trait/1.2.1/source/) | 1.2.1 | MIT OR Apache-2.0 |
| [static_vcruntime](https://docs.rs/crate/static_vcruntime/3.0.0/source/) | 3.0.0 | MIT OR Apache-2.0 OR Zlib |
| [string_cache](https://docs.rs/crate/string_cache/0.11.0/source/) | 0.11.0 | MIT OR Apache-2.0 |
| [string_cache_codegen](https://docs.rs/crate/string_cache_codegen/0.11.2/source/) | 0.11.2 | MIT OR Apache-2.0 |
| [strsim](https://docs.rs/crate/strsim/0.11.1/source/) | 0.11.1 | MIT |
| [symlink](https://docs.rs/crate/symlink/0.1.0/source/) | 0.1.0 | MIT/Apache-2.0 |
| [syn](https://docs.rs/crate/syn/2.0.119/source/) | 2.0.119 | MIT OR Apache-2.0 |
| [syn](https://docs.rs/crate/syn/3.0.10/source/) | 3.0.10 | MIT OR Apache-2.0 |
| [sync_wrapper](https://docs.rs/crate/sync_wrapper/1.0.3/source/) | 1.0.3 | Apache-2.0 |
| [synstructure](https://docs.rs/crate/synstructure/0.14.0/source/) | 0.14.0 | MIT |
| [tao](https://docs.rs/crate/tao/0.38.0/source/) | 0.38.0 | Apache-2.0 |
| [tauri](https://docs.rs/crate/tauri/2.13.1/source/) | 2.13.1 | Apache-2.0 OR MIT |
| [tauri-build](https://docs.rs/crate/tauri-build/2.8.1/source/) | 2.8.1 | Apache-2.0 OR MIT |
| [tauri-codegen](https://docs.rs/crate/tauri-codegen/2.8.1/source/) | 2.8.1 | Apache-2.0 OR MIT |
| [tauri-macros](https://docs.rs/crate/tauri-macros/2.8.1/source/) | 2.8.1 | Apache-2.0 OR MIT |
| [tauri-plugin-single-instance](https://docs.rs/crate/tauri-plugin-single-instance/2.5.5/source/) | 2.5.5 | Apache-2.0 OR MIT |
| [tauri-runtime](https://docs.rs/crate/tauri-runtime/2.13.1/source/) | 2.13.1 | Apache-2.0 OR MIT |
| [tauri-runtime-wry](https://docs.rs/crate/tauri-runtime-wry/2.14.0/source/) | 2.14.0 | Apache-2.0 OR MIT |
| [tauri-utils](https://docs.rs/crate/tauri-utils/2.11.1/source/) | 2.11.1 | Apache-2.0 OR MIT |
| [tauri-winres](https://docs.rs/crate/tauri-winres/0.3.7/source/) | 0.3.7 | MIT |
| [tempfile](https://docs.rs/crate/tempfile/3.27.0/source/) | 3.27.0 | MIT OR Apache-2.0 |
| [tendril](https://docs.rs/crate/tendril/0.5.1/source/) | 0.5.1 | MIT OR Apache-2.0 |
| [thiserror](https://docs.rs/crate/thiserror/2.0.21/source/) | 2.0.21 | MIT OR Apache-2.0 |
| [thiserror-impl](https://docs.rs/crate/thiserror-impl/2.0.21/source/) | 2.0.21 | MIT OR Apache-2.0 |
| [thread_local](https://docs.rs/crate/thread_local/1.1.10/source/) | 1.1.10 | MIT OR Apache-2.0 |
| [time](https://docs.rs/crate/time/0.3.55/source/) | 0.3.55 | MIT OR Apache-2.0 |
| [time-core](https://docs.rs/crate/time-core/0.1.9/source/) | 0.1.9 | MIT OR Apache-2.0 |
| [time-macros](https://docs.rs/crate/time-macros/0.2.32/source/) | 0.2.32 | MIT OR Apache-2.0 |
| [tinystr](https://docs.rs/crate/tinystr/0.8.5/source/) | 0.8.5 | Unicode-3.0 |
| [tokio](https://docs.rs/crate/tokio/1.54.2/source/) | 1.54.2 | MIT |
| [tokio-macros](https://docs.rs/crate/tokio-macros/2.7.2/source/) | 2.7.2 | MIT |
| [tokio-native-tls](https://docs.rs/crate/tokio-native-tls/0.3.1/source/) | 0.3.1 | MIT |
| [tokio-tungstenite](https://docs.rs/crate/tokio-tungstenite/0.28.0/source/) | 0.28.0 | MIT |
| [tokio-util](https://docs.rs/crate/tokio-util/0.7.20/source/) | 0.7.20 | MIT |
| [toml](https://docs.rs/crate/toml/1.2.3+spec-1.1.0/source/) | 1.2.3+spec-1.1.0 | MIT OR Apache-2.0 |
| [toml_datetime](https://docs.rs/crate/toml_datetime/1.1.3+spec-1.1.0/source/) | 1.1.3+spec-1.1.0 | MIT OR Apache-2.0 |
| [toml_parser](https://docs.rs/crate/toml_parser/1.1.7+spec-1.1.0/source/) | 1.1.7+spec-1.1.0 | MIT OR Apache-2.0 |
| [toml_writer](https://docs.rs/crate/toml_writer/1.2.0+spec-1.1.0/source/) | 1.2.0+spec-1.1.0 | MIT OR Apache-2.0 |
| [tower](https://docs.rs/crate/tower/0.5.3/source/) | 0.5.3 | MIT |
| [tower-http](https://docs.rs/crate/tower-http/0.6.11/source/) | 0.6.11 | MIT |
| [tower-layer](https://docs.rs/crate/tower-layer/0.3.3/source/) | 0.3.3 | MIT |
| [tower-service](https://docs.rs/crate/tower-service/0.3.3/source/) | 0.3.3 | MIT |
| [tracing](https://docs.rs/crate/tracing/0.1.45/source/) | 0.1.45 | MIT |
| [tracing-appender](https://docs.rs/crate/tracing-appender/0.2.6/source/) | 0.2.6 | MIT |
| [tracing-attributes](https://docs.rs/crate/tracing-attributes/0.1.32/source/) | 0.1.32 | MIT |
| [tracing-core](https://docs.rs/crate/tracing-core/0.1.37/source/) | 0.1.37 | MIT |
| [tracing-log](https://docs.rs/crate/tracing-log/0.2.0/source/) | 0.2.0 | MIT |
| [tracing-subscriber](https://docs.rs/crate/tracing-subscriber/0.3.24/source/) | 0.3.24 | MIT |
| [tray-icon](https://docs.rs/crate/tray-icon/0.27.0/source/) | 0.27.0 | MIT OR Apache-2.0 |
| [try-lock](https://docs.rs/crate/try-lock/0.2.5/source/) | 0.2.5 | MIT |
| [tungstenite](https://docs.rs/crate/tungstenite/0.28.0/source/) | 0.28.0 | MIT OR Apache-2.0 |
| [typeid](https://docs.rs/crate/typeid/1.0.3/source/) | 1.0.3 | MIT OR Apache-2.0 |
| [typenum](https://docs.rs/crate/typenum/1.20.1/source/) | 1.20.1 | MIT OR Apache-2.0 |
| [unicode-ident](https://docs.rs/crate/unicode-ident/1.0.27/source/) | 1.0.27 | (MIT OR Apache-2.0) AND Unicode-3.0 |
| [unicode-segmentation](https://docs.rs/crate/unicode-segmentation/1.14.0/source/) | 1.14.0 | MIT OR Apache-2.0 |
| [url](https://docs.rs/crate/url/2.5.9/source/) | 2.5.9 | MIT OR Apache-2.0 |
| [urlpattern](https://docs.rs/crate/urlpattern/0.6.0/source/) | 0.6.0 | MIT |
| [utf-8](https://docs.rs/crate/utf-8/0.7.6/source/) | 0.7.6 | MIT OR Apache-2.0 |
| [utf8_iter](https://docs.rs/crate/utf8_iter/1.1.0/source/) | 1.1.0 | Apache-2.0 OR MIT |
| [utf_types](https://docs.rs/crate/utf_types/1.0.0/source/) | 1.0.0 | Apache-2.0 OR MIT |
| [uuid](https://docs.rs/crate/uuid/1.29.3/source/) | 1.29.3 | Apache-2.0 OR MIT |
| [version_check](https://docs.rs/crate/version_check/0.9.5/source/) | 0.9.5 | MIT/Apache-2.0 |
| [vswhom](https://docs.rs/crate/vswhom/0.1.0/source/) | 0.1.0 | MIT |
| [vswhom-sys](https://docs.rs/crate/vswhom-sys/0.1.3/source/) | 0.1.3 | MIT |
| [walkdir](https://docs.rs/crate/walkdir/2.5.1/source/) | 2.5.1 | Unlicense/MIT |
| [want](https://docs.rs/crate/want/0.3.2/source/) | 0.3.2 | MIT |
| [web-time](https://docs.rs/crate/web-time/1.1.0/source/) | 1.1.0 | MIT OR Apache-2.0 |
| [web_atoms](https://docs.rs/crate/web_atoms/0.3.0/source/) | 0.3.0 | MIT OR Apache-2.0 |
| [webview2-com](https://docs.rs/crate/webview2-com/0.39.1/source/) | 0.39.1 | MIT |
| [webview2-com-macros](https://docs.rs/crate/webview2-com-macros/0.8.1/source/) | 0.8.1 | MIT |
| [webview2-com-sys](https://docs.rs/crate/webview2-com-sys/0.39.1/source/) | 0.39.1 | MIT |
| [weezl](https://docs.rs/crate/weezl/0.1.12/source/) | 0.1.12 | MIT OR Apache-2.0 |
| [winapi-util](https://docs.rs/crate/winapi-util/0.1.11/source/) | 0.1.11 | Unlicense OR MIT |
| [window-vibrancy](https://docs.rs/crate/window-vibrancy/0.8.1/source/) | 0.8.1 | Apache-2.0 OR MIT |
| [windows](https://docs.rs/crate/windows/0.62.2/source/) | 0.62.2 | MIT OR Apache-2.0 |
| [windows-collections](https://docs.rs/crate/windows-collections/0.3.2/source/) | 0.3.2 | MIT OR Apache-2.0 |
| [windows-core](https://docs.rs/crate/windows-core/0.62.2/source/) | 0.62.2 | MIT OR Apache-2.0 |
| [windows-future](https://docs.rs/crate/windows-future/0.3.2/source/) | 0.3.2 | MIT OR Apache-2.0 |
| [windows-implement](https://docs.rs/crate/windows-implement/0.60.2/source/) | 0.60.2 | MIT OR Apache-2.0 |
| [windows-interface](https://docs.rs/crate/windows-interface/0.59.3/source/) | 0.59.3 | MIT OR Apache-2.0 |
| [windows-link](https://docs.rs/crate/windows-link/0.101.0/source/) | 0.101.0 | MIT OR Apache-2.0 |
| [windows-link](https://docs.rs/crate/windows-link/0.2.1/source/) | 0.2.1 | MIT OR Apache-2.0 |
| [windows-numerics](https://docs.rs/crate/windows-numerics/0.3.1/source/) | 0.3.1 | MIT OR Apache-2.0 |
| [windows-result](https://docs.rs/crate/windows-result/0.4.1/source/) | 0.4.1 | MIT OR Apache-2.0 |
| [windows-strings](https://docs.rs/crate/windows-strings/0.5.1/source/) | 0.5.1 | MIT OR Apache-2.0 |
| [windows-sys](https://docs.rs/crate/windows-sys/0.101.0/source/) | 0.101.0 | MIT OR Apache-2.0 |
| [windows-sys](https://docs.rs/crate/windows-sys/0.61.2/source/) | 0.61.2 | MIT OR Apache-2.0 |
| [windows-threading](https://docs.rs/crate/windows-threading/0.2.1/source/) | 0.2.1 | MIT OR Apache-2.0 |
| [windows-version](https://docs.rs/crate/windows-version/0.1.7/source/) | 0.1.7 | MIT OR Apache-2.0 |
| [winnow](https://docs.rs/crate/winnow/1.0.5/source/) | 1.0.5 | MIT |
| [winreg](https://docs.rs/crate/winreg/0.56.0/source/) | 0.56.0 | MIT |
| [writeable](https://docs.rs/crate/writeable/0.6.4/source/) | 0.6.4 | Unicode-3.0 |
| [wry](https://docs.rs/crate/wry/0.58.2/source/) | 0.58.2 | Apache-2.0 OR MIT |
| [yoke](https://docs.rs/crate/yoke/0.8.4/source/) | 0.8.4 | Unicode-3.0 |
| [yoke-derive](https://docs.rs/crate/yoke-derive/0.8.4/source/) | 0.8.4 | Unicode-3.0 |
| [zerocopy](https://docs.rs/crate/zerocopy/0.8.66/source/) | 0.8.66 | BSD-2-Clause OR Apache-2.0 OR MIT |
| [zerofrom](https://docs.rs/crate/zerofrom/0.1.8/source/) | 0.1.8 | Unicode-3.0 |
| [zerofrom-derive](https://docs.rs/crate/zerofrom-derive/0.1.8/source/) | 0.1.8 | Unicode-3.0 |
| [zeroize](https://docs.rs/crate/zeroize/1.9.2/source/) | 1.9.2 | Apache-2.0 OR MIT |
| [zerotrie](https://docs.rs/crate/zerotrie/0.2.5/source/) | 0.2.5 | Unicode-3.0 |
| [zerovec](https://docs.rs/crate/zerovec/0.11.9/source/) | 0.11.9 | Unicode-3.0 |
| [zerovec-derive](https://docs.rs/crate/zerovec-derive/0.11.7/source/) | 0.11.7 | Unicode-3.0 |
| [zlib-rs](https://docs.rs/crate/zlib-rs/0.6.10/source/) | 0.6.10 | Zlib |
| [zmij](https://docs.rs/crate/zmij/1.0.23/source/) | 1.0.23 | MIT |
| [zune-core](https://docs.rs/crate/zune-core/0.5.3/source/) | 0.5.3 | MIT OR Apache-2.0 OR Zlib |
| [zune-jpeg](https://docs.rs/crate/zune-jpeg/0.5.15/source/) | 0.5.15 | MIT OR Apache-2.0 OR Zlib |

</details>

## 变更记录 (Changelog)

- 2026-12-22 记录 SDK 来源、前端许可原文和 Windows 目标的 Rust 依赖索引。
