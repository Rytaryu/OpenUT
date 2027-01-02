<!-- source: README.md sha256:49bbda21a39c -->

[日本語](../../../README.md) | [English](../en/README.md) | 繁體中文

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="../../design/ui/brand/openut-logo-on-dark.svg">
    <img src="../../design/ui/brand/openut-logo-on-light.svg" alt="OpenUT" width="400">
  </picture>
</p>

<p align="center">在 Windows 的 SteamVR 上替代 VIVE Hub 使用 VIVE 自定位追蹤器的非官方軟體</p>

<p align="center">
  <a href="https://github.com/Rytaryu/OpenUT/actions/workflows/ci.yml"><img src="https://github.com/Rytaryu/OpenUT/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI"></a>
  <a href="../../../LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="License: MIT"></a>
  <img src="https://img.shields.io/badge/platform-Windows-0078D4.svg" alt="Platform: Windows">
  <img src="https://img.shields.io/badge/status-in%20development-orange.svg" alt="Status: in development">
</p>

<p align="center">OpenUT 為非官方軟體，與 HTC、VIVE 或 Valve 無關，也未獲得其認可或支援。</p>

## 什麼是 OpenUT

OpenUT 是一款電腦端軟體（使用 Rust 開發），可讓您在 Windows 的 SteamVR 上使用 VIVE 自定位追蹤器，無須透過 VIVE Hub。

- **在電腦端處理日常使用**：無須啟動 VIVE Hub，即可透過 OpenUT 開始追蹤、將資料傳送至 SteamVR、進行空間校正、配對追蹤器，以及建立房間地圖（追蹤器設定）。
- **預防異常並提供引導**：內建機制可避免 VIVE Hub 常見的「部分追蹤器無法開始追蹤」問題。即使如此仍無法開始追蹤時，主視窗會顯示處理方式。
- **失去追蹤時仍持續傳送位置**：當追蹤器無法透過相機追蹤時，會根據頭戴式裝置和其他追蹤器的動作來估算其位置。這是預計於下一個版本（0.2.0）加入的實驗性功能。
- **也支援與 VIVE Hub 併用**：具備監控 VIVE Hub 記錄的功能，可說明無法開始追蹤或追蹤中斷的原因與處理方式。

## 目前提供的功能

目前處於**封閉測試**階段。最新的公開版本為 0.1.6，開發者每天皆僅使用 OpenUT 進行全身追蹤，完全不使用 VIVE Hub。

| 功能 | 狀態 | 說明 |
|---|---|---|
| 不使用 VIVE Hub 進行追蹤 | 可使用 | 與接收器連線、開始追蹤、傳送資料至 SteamVR |
| 空間校正 | 可使用 | 在 VR 中將追蹤器與控制器靠在一起拿著，並畫 8 字形 |
| 配對與追蹤器設定 | 可使用 | 解除配對尚未在實機上完成確認 |
| 應用程式內更新 | 可使用 | 可從設定的「關於」進行更新 |
| 建立問題回報用檔案 | 可使用 | 不會自動傳送。您可以將經過匿名處理的檔案附加於問題回報中 |
| VIVE Hub 記錄監控與引導 | 可使用 | 與 VIVE Hub 併用時的異常偵測、引導、通知及每日統計 |
| 失去追蹤時估算位置 | 下一個版本（0.2.0） | 實驗性功能，可在設定中關閉 |
| 韌體更新 | 無法使用 | 請繼續使用 VIVE Hub |

已知的限制整理於[已知限制與已確認的組合](../known-issues.md)（日文頁面）。

OpenUT 傳送給追蹤器與接收器的指令，僅限於設計清單（[docs/design/commands.md](../../design/commands.md)）中所列項目。不會傳送寫入韌體或恢復原廠設定等可能損壞裝置的指令。

## 系統需求

- **作業系統**：Windows
- **VR 環境**：SteamVR
- **硬體裝置**：VIVE 自定位追蹤器、VIVE 無線接收器

OpenUT 不會覆寫追蹤器的韌體，也不會替換追蹤器內部的處理程式。更新韌體與驅動程式時，請繼續使用 **VIVE Hub**。

## 開始使用

目前僅發布封閉測試版，尚未對一般大眾開放介紹，正朝著正式公開版（1.0.0）進行準備。

已取得封閉測試版的使用者，請參閱以下指南。

以下指南連結皆指向英文頁面（已知限制頁面為日文頁面）：

- [入門指南（安裝、首次啟動與切回 VIVE Hub 的步驟）](../en/getting-started.md)
- [日常使用方式](../en/daily-use.md)
- [配對](../en/pairing.md)
- [追蹤器設定（建立追蹤地圖）](../en/setup.md)
- [更新與解除安裝](../en/update-and-uninstall.md)
- [手動修復 SteamVR 驅動程式](../en/steamvr-driver.md)
- [疑難排解](../en/troubleshooting.md)
- [已知限制與已確認的組合](../known-issues.md)（日文）

## 未來規劃

| 階段 | 開發項目 | 狀態 |
|---|---|---|
| 基礎建設 | 檢查機制、記錄匿名處理、重播測試、VIVE Hub 記錄讀取 | 已完成 |
| 記錄監控（與 VIVE Hub 併用） | 異常偵測與引導、每日統計、通知、系統匣與主視窗 | 已完成 |
| 不使用 VIVE Hub 的基本功能 | 接收器連線、追蹤、SteamVR 整合、空間校正、配對、追蹤器設定 | 已完成（於 2026 年 12 月 8 日以 0.1.0 版公開） |
| 品質改善（0.1.x） | 修正實際使用時發現的問題、改善校正功能 | 已公開 0.1.6（2026 年 12 月 17 日） |
| 0.2.0 | 失去追蹤時估算位置 | 於開發版確認中 |
| 1.0.0（正式公開） | 分開提供穩定版與測試版、支援英文、中文與韓文 | 準備中 |

## 給有興趣參與開發的人

本專案由多個 AI 代理分工開發，並透過 Issue 與 PR 交接工作。歡迎外部提交 Issue 與 PR，但採用與否將由專案方決定。

### 建置與檢查

本專案使用 Rust 開發（工具鏈於 `rust-toolchain.toml` 中指定）。提交 PR 前，請執行以下檢查：

```bash
bash .github/scripts/verify.sh
```

### 主要文件

- [AGENTS.md](../../../AGENTS.md) — 參與開發的所有代理與開發者適用的共同規則
- [docs/project/STATUS.md](../../project/STATUS.md) — 目前進度與後續工作
- [docs/product/PRD.md](../../product/PRD.md) — 產品需求（PRD）
- [docs/design/overview.md](../../design/overview.md) — 設計概要
- [docs/project/OPERATING.md](../../project/OPERATING.md) — 開發體制、流程與 PR 及審查規範

### 貼上記錄時的注意事項

在 Issue 或 PR 中貼上記錄時，請將**序號、無線位址、Wi-Fi 名稱與密碼、電腦名稱、使用者資料夾名稱**替換並刪除，並在貼出前自行確認內容。由於追蹤器內的記錄包含身體動作（位置與方向）的資料，請由貼文者自行判斷是否適合公開。

## 注意事項與授權

- 傳送指令給接收器或追蹤器的軟體可能會損壞裝置。本儲存庫的程式碼**不提供任何擔保**。
- 本儲存庫不包含 HTC 的二進位檔案或韌體、未標示授權的他人程式碼，以及未經匿名處理的使用者記錄。
- 授權條款：MIT License（[LICENSE](../../../LICENSE)）
- `.claude/skills/` 中存放的是開發用 AI 使用的技能，並非 OpenUT 的一部分，各技能分別遵循其原始發布來源的授權條款（[.claude/skills/README.md](../../../.claude/skills/README.md)）。
- 本翻譯由 AI 製作，若有任何修正建議，歡迎[提交 Issue](https://github.com/Rytaryu/OpenUT/issues/new)。
