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

- **日々の利用を PC 側で受け持つ**: トラッキングの開始、SteamVR への受け渡し、スペースキャリブレーション、ペアリング、部屋の地図の作成（セットアップ）までを OpenUT で行えるようにすることを目指しています。
- **不調の予防と立て直し**: VIVE Hub で起きがちな「一部のトラッカーでトラッキングが始まらない」不具合を起こさない仕組みと、トラッカー内の不具合（暴走やクラッシュ）の検知・立て直しを目指しています。
- **VIVE Hub との併用にも対応**: VIVE Hub のログを監視し、トラッキングが始まらない・途切れる理由と対処を案内する機能も備えています。

## いまできること

現在、**開発中**です。VIVE Hub と併用する機能から実用に入れつつ、VIVE Hub を使わずに動かす基本機能の実機確認を進めています。

| 機能 | 状況 | 補足 |
|---|---|---|
| VIVE Hub のログ監視と案内 | 使える（実機で確かめた） | 不調の検出、案内、通知、日ごとの集計、トレイとメインウィンドウが実機で稼働中 |
| ドングルの状態・姿勢の読み取り | 使える（実機で確かめた） | VIVE Hub を動かしたまま、ドングルから状態や姿勢を読む機能 |
| ログの匿名化・再生テスト | 使える（実機で確かめた） | シリアル番号などの個人情報を置き換える機能と、保存したログの再生テスト |
| VIVE Hub を使わないトラッキング | 実装はあるが、実機で確かめている途中 | SteamVR への受け渡しを含む実装は完了。機器へ命令を送る部分は実機で確認中 |
| スペースキャリブレーション | 実装はあるが、実機で確かめている途中 | VR 内での位置合わせの実装は完了。実機で確認中 |
| ペアリング・セットアップ | 実装はあるが、実機で確かめている途中 | ペアリングと部屋の地図の作成の実装は完了。実機で確認中 |
| 暴走・クラッシュの検知と立て直し | これから | 基本動作を実機で確かめたあとで進めます |
| 不調時のログ収集と送信 | これから | 匿名化したうえで、利用者が中身を確かめてから送れる形にする予定です |

安全のため、実機で確かめる前の命令は通常版のビルドでは送らないようにしています。

## 要るもの

- **OS**: Windows
- **VR 環境**: SteamVR
- **機器**: VIVE Ultimate Tracker、VIVE Wireless Dongle

OpenUT はトラッカーのファームウェアの書き換えや、トラッカー内の処理の差し替えは行いません。ファームウェアとドライバーの更新には、引き続き **VIVE Hub** を使います。

## 使ってみるには

現在、クローズドベータ（`0.1.0-beta.1`）に向けた準備を進めています。一般向けのダウンロード案内はまだ公開していません。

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
| ログ監視（VIVE Hub と併用） | 不調の検出と案内、日ごとの集計、通知、トレイとメインウィンドウ | 実機で運用中 |
| VIVE Hub を使わない基本機能 | ドングル接続、トラッキング、SteamVR 連携、スペースキャリブレーション、ペアリング、セットアップ | 実装済み・実機で確認中 |
| 仕上げと安定化 | 暴走やクラッシュの検知と立て直し、不調時のログ収集と送信、案内や見た目の仕上げ | これから |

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
