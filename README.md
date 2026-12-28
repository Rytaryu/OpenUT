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
  <img src="https://img.shields.io/badge/status-in%20development-orange.svg" alt="Status: in development">
</p>

<p align="center">An unofficial companion and replacement runtime for VIVE Ultimate Trackers on Windows + SteamVR.<br>Not affiliated with HTC, VIVE, or Valve. Documents are in Japanese.</p>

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

OpenUT は、VIVE Hub の代わりに VIVE Ultimate Tracker を Windows の SteamVR で使うための、PC 側のソフトウェアです（Rust 製）。

- **日々の利用を PC 側で受け持つ**: トラッキングの開始、SteamVR への受け渡し、スペースキャリブレーション、ペアリング、部屋の地図の作成（セットアップ）を、VIVE Hub を起動せずに OpenUT で行えます。
- **不調の予防と案内**: VIVE Hub で起きがちな「一部のトラッカーでトラッキングが始まらない」不具合を避ける仕組みを入れています。それでもトラッキングが始まらないときは、メインウィンドウに対処を表示します。
- **トラッキングが途切れても位置を渡し続ける**: カメラでの追跡を失ったトラッカーの位置を、ヘッドセットやほかのトラッカーの動きから推定します。次のバージョン（0.2.0）に入る試験的な機能です。
- **VIVE Hub との併用にも対応**: VIVE Hub のログを監視し、トラッキングが始まらない・途切れる理由と対処を案内する機能も備えています。

## いまできること

現在、**クローズドベータ**です。最新の公開版は 0.1.6 で、開発者は VIVE Hub を使わずに、OpenUT だけで毎日のフルトラッキングを行っています。

| 機能 | 状況 | 補足 |
|---|---|---|
| VIVE Hub を使わないトラッキング | 使える | ドングルとの接続、トラッキングの開始、SteamVR への受け渡し |
| スペースキャリブレーション | 使える | VR の中で、トラッカーとコントローラーを重ねて持ち、八の字を描きます |
| ペアリング・セットアップ | 使える | ペアリングの解除は、実機での確認がまだ済んでいません |
| アプリ内からの更新 | 使える | 設定の「バージョン情報」から更新できます |
| 問題の報告用ファイルの作成 | 使える | 自動では送信しません。匿名化したファイルを、問題の報告に添付できます |
| VIVE Hub のログ監視と案内 | 使える | VIVE Hub と併用するときの、不調の検出、案内、通知、日ごとの集計 |
| トラッキング喪失中の位置の推定 | 次のバージョン（0.2.0） | 試験的な機能です。設定でオフにできます |
| ファームウェアの更新 | できない | 引き続き VIVE Hub を使います |

分かっている制約は、[分かっている制約と、確かめた組み合わせ](docs/guide/known-issues.md)にまとめています。

OpenUT がトラッカーとドングルに送る命令は、設計の一覧（[docs/design/commands.md](docs/design/commands.md)）に載せたものだけです。ファームウェアの書き込みや工場出荷への初期化など、機器を壊す恐れのある命令は送りません。

## 要るもの

- **OS**: Windows
- **VR 環境**: SteamVR
- **機器**: VIVE Ultimate Tracker、VIVE Wireless Dongle

OpenUT はトラッカーのファームウェアの書き換えや、トラッカー内の処理の差し替えは行いません。ファームウェアとドライバーの更新には、引き続き **VIVE Hub** を使います。

## 使ってみるには

現在、クローズドベータ版を配布しています。一般向けの案内はまだ行っていません。一般公開（1.0.0）に向けて準備を進めています。

クローズドベータ版を受け取った方は、以下のガイドをご覧ください。

- [はじめに（導入・初めての起動・VIVE Hub に戻す手順）](docs/guide/getting-started.md)
- [毎日の使い方](docs/guide/daily-use.md)
- [ペアリング](docs/guide/pairing.md)
- [セットアップ（トラッカーマップの作成）](docs/guide/setup.md)
- [更新とアンインストール](docs/guide/update-and-uninstall.md)
- [SteamVR のドライバーを手動で直す](docs/guide/steamvr-driver.md)
- [困ったとき](docs/guide/troubleshooting.md)
- [分かっている制約と、確かめた組み合わせ](docs/guide/known-issues.md)

## これからの予定

| 段階 | 作るもの | 状況 |
|---|---|---|
| 土台 | 検査、ログの匿名化、再生テスト、VIVE Hub のログ読み取り | 済み |
| ログ監視（VIVE Hub と併用） | 不調の検出と案内、日ごとの集計、通知、トレイとメインウィンドウ | 済み |
| VIVE Hub を使わない基本機能 | ドングル接続、トラッキング、SteamVR 連携、スペースキャリブレーション、ペアリング、セットアップ | 済み（0.1.0 として公開。2026 年 12 月 8 日） |
| 品質改善（0.1.x） | 使って見つかった課題の修正、キャリブレーションの改善 | 0.1.6 を公開（2026 年 12 月 17 日） |
| 0.2.0 | トラッキング喪失中の位置の推定 | 開発版で確認中 |
| 1.0.0（一般公開） | 安定版とベータ版を分けた配信、英語・中国語・韓国語への対応 | 準備中 |

## 開発に関心のある人へ

このプロジェクトは、複数の AI エージェントが役割を分けて開発しています。Issue と PR はその受け渡しに使っています。外からの Issue と PR は歓迎しますが、取り込み方はこちらで決めます。

### ビルドと検査

Rust で開発しています（ツールチェーンは `rust-toolchain.toml` で指定）。PR を出す前に、次の検査を実行してください。

```bash
bash .github/scripts/verify.sh
```

### 主な文書

- [AGENTS.md](AGENTS.md) — 開発に参加する全エージェント・開発者向けの共通ルール
- [docs/project/STATUS.md](docs/project/STATUS.md) — いまの状況と次の仕事
- [docs/product/PRD.md](docs/product/PRD.md) — 要件（PRD）
- [docs/design/overview.md](docs/design/overview.md) — 設計の概要
- [docs/project/OPERATING.md](docs/project/OPERATING.md) — 開発体制、進め方、PR とレビューの決まり

### ログを貼るときの注意

Issue や PR にログを貼るときは、**シリアル番号、無線のアドレス、Wi-Fi の名前とパスワード、PC の名前、利用者のフォルダー名**を置き換えて消し、貼る前に中身を自分で確かめてください。トラッカー内のログには体の動き（位置と向き）の記録が入るため、公開してよいかも貼る本人が判断してください。

## 注意とライセンス

- ドングルやトラッカーに命令を送るソフトウェアは、機器を壊す恐れがあります。このレポジトリのコードは**無保証**です。
- HTC のバイナリやファームウェア、ライセンス表示のない他人のコード、匿名化していない利用者のログはレポジトリに入れません。
- ライセンス: MIT License（[LICENSE](LICENSE)）
- `.claude/skills/` にあるのは、開発を担当する AI が使うスキルで、OpenUT の一部ではありません。それぞれの配布元のライセンスに従います（[.claude/skills/README.md](.claude/skills/README.md)）。
