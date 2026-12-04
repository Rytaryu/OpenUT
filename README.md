# OpenUT

VIVE Hub の代わりに、VIVE Ultimate Tracker を Windows の SteamVR で使うための、非公式のソフトウェアです。HTC、VIVE、Valve とは関係がなく、承認も支援も受けていません。

An unofficial companion and replacement runtime for VIVE Ultimate Trackers on Windows + SteamVR. Not affiliated with HTC or Valve. Documents are in Japanese.

## いまの開発の段階

現在、**開発中**です。VIVE Hub と併用する機能から実用に入れつつ、VIVE Hub を使わずに動かす機能（MVP）の実機確認を進めています。

### できていること・実機で確かめたこと

- **土台**: テスト、VIVE Hub のログの読み取りと状態管理、ログの匿名化（`openut anonymize`）、保存したログの再生テスト。
- **ログ監視（VIVE Hub と併用）**: VIVE Hub のログを読み取り、追跡が始まらない・途切れる理由の検出と案内、日ごとの集計、通知、トレイとメインウィンドウが `main` にあり、実機で運用しています。
- **ドングルの読み取り（読むだけの部分）**: VIVE Hub を動かしたまま、ドングルからトラッカーの状態や姿勢を読む部分（K1〜K3）は実機で確かめています。

### まだできないこと・実機で確認中のこと

- **VIVE Hub を使わないトラッキング・ペアリング・部屋の地図の作成（MVP）**: 実装（K1〜K6）は `main` にありますが、ドングルやトラッカーへ命令を送る部分（K4〜K6、電源操作など）は実機で確かめている途中です。安全のため、実機で確かめる前の命令は既定のビルドでは送らないようにしています。
- **使い方のガイド・FAQ・設定ガイド**: 現在は開発中のため、まだ用意していません。今後のリリースに向けて整備する予定です。

## 作るものとこれからの予定

OpenUT は、VIVE Hub の代わりに日々の利用（追跡の開始、SteamVR への受け渡し）、ペアリング、部屋の地図の作成（セットアップ）を PC 側で受け持つことを目指しています（Rust 製）。ファームウェアの書き換えや SLAM の差し替えは行いません。ファームウェアとドライバーの更新には、引き続き VIVE Hub を使います。

| 段階 | 作るもの | 状況 |
|---|---|---|
| 土台 | 検査、匿名化の道具、再生テスト、VIVE Hub のログ読み取り | 済み |
| ログ監視（VIVE Hub と併用） | 検出の規則、案内、日ごとの集計、通知、トレイとメインウィンドウ | `main` にあり、実機で運用中 |
| **MVP**（VIVE Hub の代わり） | ドングル接続（K1）、SteamVR 連携・スペースキャリブレーション（K2・K3）、VIVE Hub なしでのトラッキング（K4）、ペアリング（K5）、セットアップ（K6） | 実装は `main` にあり。読む部分（K1〜K3）は確認済み、命令を送る部分（K4〜K6）は実機で確認中 |
| 磨き | 暴走やクラッシュの検知と立て直し、案内や見た目の仕上げ、不調時のログ収集と送信 | これから（MVP を使いはじめてから） |

### 不調時のログ収集と送信（予定）

不調のときのログを集めて、送れるようにする予定です。送る前に、個人の情報（シリアル番号、無線のアドレス、Wi-Fi の情報、PC の名前など）を置き換え、**送る本人が中身を確かめてから**送る形にします。自動では送りません。なお、トラッカー内のログには体の動き（位置と向き）の記録が含まれます。

## コマンドの一覧（開発中）

実装されている主なコマンドは以下のとおりです（詳しい使い方の文書は今後整備予定です）。

- `openut` / `openut --autostart` — デスクトップアプリ（トレイ・メインウィンドウ）を起動します。
- `openut watch` / `openut replay` / `openut summarize` — VIVE Hub のログ監視、保存したログの再生、日ごとの集計を行います。
- `openut anonymize` — VIVE Hub のログから個人情報を置き換えて匿名化します。
- `openut driver <register|unregister|hub-off|hub-on|status>` — SteamVR ドライバーの登録・解除や、VIVE Hub との切り替え状態を確認します。
- `openut run [--config FILE] [--record]` — ランタイムを実行します。
- `openut bundle` / `openut calib-replay` / `openut pose-compare` — 開発・解析向けのコマンド（トラッカー内のログの束の解析、キャリブレーション試行の再生、姿勢の比較）です。

## 開発の進め方と文書の案内

複数の AI エージェントが役割を分けて開発しています。Issue と PR は、その受け渡しに使っています。外からの Issue と PR は歓迎しますが、取り込み方はこちらで決めます。

- [AGENTS.md](AGENTS.md) — このレポジトリで働く全エージェントへの共通ルール（公開レポジトリの決まり、コードの決まり）
- [docs/project/STATUS.md](docs/project/STATUS.md) — いまの状況と次の仕事
- [docs/project/OPERATING.md](docs/project/OPERATING.md) — 開発体制、進め方、PR とレビューの決まり
- [docs/project/DECISIONS.md](docs/project/DECISIONS.md) — 決定の記録
- [docs/product/PRD.md](docs/product/PRD.md) — 要件（PRD）
- [docs/design/overview.md](docs/design/overview.md) — 設計の概要（各機能の設計は `docs/design/` 以下）
- [docs/research/](docs/research/) — ログの解析と先行事例（設計の根拠）

Issue や PR にログを貼るときは、シリアル番号、無線のアドレス、Wi-Fi の情報、PC の名前、利用者のフォルダー名を消し、貼る前に中身を自分で確かめてください。トラッカー内のログには体の動き（位置と向き）の記録が入っているため、それを公開してよいかも貼る本人が判断してください。

## 入れないもの

- HTC のバイナリ、ファームウェア、HTC の更新サーバーへの問い合わせに使う値
- ライセンスの表示がない他人のコード
- 匿名化していない利用者のログ（シリアル番号、無線のアドレス、Wi-Fi の情報、PC の名前、利用者のフォルダー名を置き換えたものだけを入れる）

## 注意

ドングルやトラッカーに命令を送るソフトウェアは、機器を壊す恐れがあります。このレポジトリのコードは無保証です。

## ライセンス

MIT License（[LICENSE](LICENSE)）

`.claude/skills/` にあるのは、開発を担当する AI が使うスキルで、OpenUT の一部ではありません。それぞれの配布元のライセンスに従います（[.claude/skills/README.md](.claude/skills/README.md)）。
