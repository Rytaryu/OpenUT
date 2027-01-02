日本語 | [English](docs/guide/en/README.md)

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/design/ui/brand/openut-logo-on-dark.svg">
    <img src="docs/design/ui/brand/openut-logo-on-light.svg" alt="OpenUT" width="400">
  </picture>
</p>

<p align="center">VIVE Hub の代わりに、VIVE Ultimate Tracker を Windows の SteamVR で使うための非公式ソフトウェア</p>

<p align="center">
  <a href="https://github.com/Rytaryu/OpenUT/actions/workflows/ci.yml"><img src="https://github.com/Rytaryu/OpenUT/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="License: MIT"></a>
  <img src="https://img.shields.io/badge/platform-Windows-0078D4.svg" alt="Platform: Windows">
  <img src="https://img.shields.io/badge/status-beta-orange.svg" alt="Status: beta">
</p>

<p align="center">OpenUT は非公式のソフトウェアです。HTC、VIVE、Valve とは関係がなく、承認も支援も受けていません。</p>

<p align="center">
  <img src="docs/design/ui/brand/readme-window.png" alt="OpenUT のメインウィンドウ。3 台のトラッカーが接続済み" width="830">
</p>
<p align="center">メインウィンドウ（開発中の画面のイメージ）</p>

<p align="center">
  <img src="docs/design/ui/brand/readme-calibration.png" alt="VR の中で、キャリブレーションをしているところ" width="830">
</p>
<p align="center">VR の中のキャリブレーション（開発中の画面のイメージ）</p>

## OpenUT とは

OpenUT は VIVE Hub を起動せずに VIVE Ultimate Tracker を SteamVR で使うための、Windows 用のソフトウェアです。トラッキング、ペアリング、セットアップ、スペースキャリブレーションを OpenUT だけで行えます。

## 特長

- VIVE Hub で起きがちな「一部のトラッカーでトラッキングが始まらない」不具合を避けます。それでも始まらないときは、メインウィンドウに対処を表示します。
- トラッキングが途切れても、ヘッドセットやほかのトラッカーの動きからトラッカーの位置を推定して、SteamVR に渡し続けます（試験的な機能です。設定でオフにできます）。
- 保存したキャリブレーションが有効なあいだは、起動のたびにキャリブレーションをやり直す必要がありません。
- VIVE Hub を使い続ける場合も、VIVE Hub のログから、トラッキングが始まらない・途切れる理由と対処を案内します。

## 動作環境

- Windows
- SteamVR
- VIVE Ultimate Tracker と VIVE Wireless Dongle

ファームウェアとドライバーの更新には、引き続き VIVE Hub を使います。OpenUT はトラッカーのファームウェアを書き換えません。

## 導入とガイド

現在はクローズドベータで、一般向けの案内はまだ行っていません。一般公開（1.0.0）に向けて準備を進めています。

クローズドベータ版を受け取った方は、[はじめに](docs/guide/getting-started.md)の手順で導入してください。

| ガイド | 内容 |
|---|---|
| [はじめに](docs/guide/getting-started.md) | 導入、初めての起動、VIVE Hub に戻す手順 |
| [毎日の使い方](docs/guide/daily-use.md) | 起動からキャリブレーション、終了まで |
| [ペアリング](docs/guide/pairing.md) | トラッカーとドングルのペアリング |
| [セットアップ](docs/guide/setup.md) | トラッカーマップの作成 |
| [更新とアンインストール](docs/guide/update-and-uninstall.md) | アプリ内からの更新と、アンインストールの手順 |
| [困ったとき](docs/guide/troubleshooting.md) | 症状ごとの対処と、不具合の報告の仕方 |
| [SteamVR のドライバーを手動で直す](docs/guide/steamvr-driver.md) | トラッカーが SteamVR に表示されないときの手順 |
| [分かっている制約](docs/guide/known-issues.md) | 制約と、動作を確認した組み合わせ |

## 対応している機能

- VIVE Hub を使わないトラッキングと、SteamVR への受け渡し
- VR の中で行うスペースキャリブレーション
- ペアリングとセットアップ
- トラッキング喪失中の位置の推定（試験的な機能）
- アプリ内からの更新
- 不具合の報告用ファイルの作成（自動では送信しません）
- VIVE Hub と併用するときの、ログの監視と案内
- 日本語と英語の表示

ファームウェアの更新には対応していません。バージョンごとの変更点は[変更の記録](CHANGELOG.md)をご覧ください。

## 安全のための方針

OpenUT がトラッカーとドングルに送る命令は、設計の一覧（[docs/design/commands.md](docs/design/commands.md)）に載せたものだけです。ファームウェアの書き込みや工場出荷への初期化など、機器を壊す恐れのある命令は送りません。

ただし、ドングルやトラッカーに命令を送るソフトウェアには、機器を壊す恐れがあります。このレポジトリのコードは無保証です。

## 開発への参加

外からの Issue と PR を歓迎します。ビルドの方法、主な文書、ログを貼るときの注意は [CONTRIBUTING.md](CONTRIBUTING.md) にまとめています。

## ライセンス

MIT License（[LICENSE](LICENSE)）です。`.claude/skills/` にあるのは開発を担当する AI が使うスキルで、OpenUT の一部ではありません。それぞれの配布元のライセンスに従います（[.claude/skills/README.md](.claude/skills/README.md)）。
