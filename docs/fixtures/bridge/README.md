# TS3 Bridge 跨语言协议测试夹具

本目录保存 Rust（`src-tauri/src/sources/ts3/protocol/`）与 C++17 插件（`ts3-plugin/src/protocol/`）共同读取的确定性线协议测试夹具。**所有密钥、Nonce 与证明值均为公开合成测试数据，不包含任何真实凭据。**

| 文件 | 内容 |
| :--- | :--- |
| `messages.json` | `messages` 为合法消息的规范紧凑 JSON 行（不含末尾 `\n`），双方须可解析并原样重编码；`invalid` 为拒绝样例及一致的错误码，涵盖顶层、嵌套成员和未知字段内的重复键。 |
| `b01_stream.json` | B01 流式解析用例：`chunks` 为按十六进制编码的字节片段，支持拆包（含 UTF-8 字节中间切断）、粘包、非法 JSON、非法 UTF-8、精确 `65536` 字节边界、`65537` 字节超长帧、空行与未完成帧。 |
| `b01_snapshot.json` | B01 快照分片用例：正常多片/单片重组、起始跳号、重复乱序、缺片、`totalChunks`/`voiceSessionId` 元数据不一致、未收齐 `finish`、累计超过 `524288` 字节拒绝及非法快照负载（含重组后成员键重复）。 |
| `b02_auth_vectors.json` | B02 共享测试向量：SHA-256、HMAC-SHA256（含 RFC 4231 公开用例）与双向鉴权原文拼接 / `serverProof` / `clientProof`；`tokenHex` 等全部为合成值。 |

## 约定

- 帧编码为紧凑 UTF-8 JSON 对象加单个 `\n`；单帧上限 `65536` 字节（不含 `\n`），分片快照重组后负载上限 `524288` 字节。
- 证明原文`serverProof = HMAC-SHA256(token, clientNonce + ":" + serverNonce)`，`clientProof = HMAC-SHA256(token, serverNonce + ":" + clientNonce)`，输出 64 位小写 hex。
- Rust 测试位于 `src-tauri/src/sources/ts3/protocol/tests.rs`，C++ 测试位于 `ts3-plugin/tests/protocol_tests.cpp`（经 `ctest` 运行 `bridge_protocol`）。

## 变更记录 (Changelog)

| 日期 | 变更简述 |
| :--- | :--- |
| 2026-12-18 | 建立 M3-T1 Bridge 协议跨语言合成夹具与索引说明。 |
| 2026-12-19 | 补充顶层、嵌套对象与分片重组后重复键的跨语言拒绝样例，包含转义还原后相同的键。 |
