# 長く有効な設定の状態（PM が更新する）

認証、Secrets、アプリ、外部のサービス、オーナーの PC の用意のうち、**1 度済ませれば長く有効なもの**の状態を書く（D-151。#362）。オーナーに設定や確認を頼む前に、ここと `DECISIONS.md` を検索する（`docs/project/roles/README.md` の 8 章の「頼む前に確かめる」）。秘密の値は書かない。Issue の一覧の写しにはしない（1 回きりの依頼は書かない）。

**状態の語**

| 語 | 意味 |
|---|---|
| 報告済み | オーナーが「済ませた」と答えた。PM や担当の側では確かめていない |
| 存在確認済み | あることを、ワークフローの実行などで確かめた（中身や働きは確かめていない） |
| 動作確認済み | 本番の使い方で、働いたことを確かめた |
| 未確認 | 済んだかどうか、分からない。**やり直しを頼む前に、状態の確認を頼む** |
| 失効 | 前は有効だったが、いまは使えない・使わない |

「報告済み」「存在確認済み」「動作確認済み」のものは、変わった・失効したという根拠がないかぎり、やり直しを頼まない。

## GitHub（レポジトリの設定。レポジトリの中からは読めない）

| 対象 | 状態 | 根拠 | 確かめた日 |
|---|---|---|---|
| Secrets `GEMINI_API_KEY`（課金を有効にしていないプロジェクトのキー） | 動作確認済み（本番の `docs-agent.yml` で、エージェントが README を書いた。12/4 の 2 回目。1 回目は、サーバーの側で取り消された） | #279、D-116、PR #472、D-186 | 12/4 |
| Secrets `DOCS_APP_PRIVATE_KEY`、Variables `DOCS_APP_ID`（アプリ `openut-docs`） | 動作確認済み（この鍵で作ったトークンで、`openut-docs[bot]` が着手のコメントを書き、PR #472 を作った。その PR で CI が動き、`role:review` の知らせも届いた） | #279、D-116、PR #472、D-186 | 12/4 |
| GitHub App `openut-docs`（オーナーのアカウントに作成。このレポジトリにインストール） | 報告済み | #279（オーナーの答え 12/2 15:55）、D-145 | 12/2 |
| Actions のポリシー「PR Target」（`handoff-events.yml`・`handoff.yml` に `pull_request_target` を許可） | 動作確認済み（12/3 11:11 から、PR へのラベルで `handoff-events` が成功している） | #333、#332、D-136 | 12/3 |
| 受け渡しの仕組み（`handoff.yml`）のマージと Issue のクローズの権限 | 動作確認済み（毎日、承認された PR をマージしている。ワークフローのファイルを変える PR も、仕組みがマージする。#385） | `roles/README.md` の 6 章 | 12/4 |
| `schedule` で起きるワークフロー（`handoff.yml` の 1 時間ごとの見直し、`docs-agent.yml` の 1 時間ごと） | **まばらにしか動かない**（12/5〜12/7 は、`handoff.yml` も `docs-agent.yml` も 8 時間に 1 回ほど。その前は、`handoff.yml` は 11/30 から 1 日 1 回ほどで、12/3 22:53 のあとは実行がない。`docs-agent.yml` は、main に入ってから 12 時間、`schedule` の実行が 0 回）。原因は分かっていない（GitHub の側。レポジトリの中からは直せない）。コメント、CI の完了、クローズ、ラベルのきっかけでは動いている。**`schedule` だけに頼る動き（ドキュメント担当のやり直し、承認のあとの取りこぼしの拾い直し、これから入る `security-alerts.yml` の 6 時間ごと）は、PM が定期の回で見る**（ドキュメント担当は、ラベルの付け直しで起こせる） | Actions の実行の一覧（`gh api "repos/Rytaryu/OpenUT/actions/workflows/<名前>/runs?event=schedule"`）、#224 の 12/4 のコメント | 12/7 |
| Windows のビルド（`build.yml`）の成果物 `openut-windows-x64`・`openut-windows-x64-trial` | 動作確認済み（main へのマージのたびに作られる。保存は 30 日） | Actions の実行の一覧 | 12/3 |
| ラベル（管理: `role:*`・`backlog`・`needs-human`・`waiting`・`deferred`・`needs-triage`・`wake`。種別 7 つ〔`testing` を含む〕。対象領域 13 個。補助 `performance`・`security`・`accessibility`。名前と説明は英語） | 動作確認済み（12/4 の昼に PM が作り、夕方に #485 の整理をした: `tracking-issue` と `pairing` を消し、`setup` → `mapping`、`logging` → `diagnostics` に改名。open の Issue の全部に付いている）。一覧は GitHub のラベルの画面が正 | #464、D-185、#485、D-187、`roles/README.md` の 2 章（PR #492 のあと） | 12/4 |
| Code Scanning の監視（`security-alerts.yml`） | **定期の集計は止めた**。Code Scanning のアラートは、オーナーが Security のタブで確認する。状態の Issue（#571）は閉じた。ワークフローは、手動（`workflow_dispatch`）でだけ起こせる。PR の CodeQL のチェックは、レビュー担当が確認する | D-233、PR #625 | 2026-12-06 |
| GitHub の「変えられないリリース」（release immutability。レポジトリの設定の Releases） | **有効**。公開したリリースのファイルとタグは差し替えられない。直しは次の番号で出す | D-237。PM が内蔵ブラウザーで設定した（オーナーの了承。12/6）。`gh api repos/Rytaryu/OpenUT/immutable-releases` で `enabled: true` を確認 | 2026-12-06 |

## 担当の起動（Claude、ChatGPT、Cloudflare）

くわしい設定の値と指示文は `docs/project/roles/claude-runner.md`。

| 対象 | 状態 | 根拠 | 確かめた日 |
|---|---|---|---|
| Claude のスケジュール済みタスク 5 つ（PM の毎日 13:07、設計の Issue 用と PR 用、UI/UX デザインの Issue 用と PR 用） | 動作確認済み（PM と設計は、12/3 に起動している。UI/UX デザインの直近の起動は確かめていない） | `claude-runner.md`、#369・PR #372 の `着手:` | 12/3 |
| イベントのサーバー（Cloudflare Workers。`https://openut-handoff-events.ryou79pd.workers.dev`。`tools/handoff-events`） | 動作している。クールダウンは 4 時間に戻った（12/28 に確認。末尾の太字）。**Worker の変数は `tools/handoff-events/wrangler.jsonc` の `vars` に書く**（D-392。ダッシュボードで足した変数は、次のデプロイで消える）。本番のクールダウンは 4 時間（`COOLDOWN_SEC` = `14400`。D-288）の決まりだが、12/23 19:01 のデプロイでダッシュボードの変数が消え、12/26 23:28 に届いた通知まで 10 分だった。12/27 0:31 からの通知は 4 時間で届いている（ダッシュボードで設定し直されたと見ている。未確認）。**PR #1272 が 12/27 8:05 に main に入り、`wrangler.jsonc` の値でデプロイされた**（マージのコミット `e849ed9` の `Workers Builds: openut-handoff-events` が 8:06 に成功）。そのあとの配信も、12/27 の 11:35 までは 4 時間の間隔だった（`/status` の `log`。レビュー担当あては 6:43 の次が 10:43、実装担当あては 7:35 の次が 11:35。12/27 13:26 に確認）。**12/27 の 14:01 から 12/28 の 1:25 までは、30 分のクールダウンで動いていた**（実装担当あての 14:01 と 18:02 の配信のあと、待機中の通知がちょうど 30 分後の 14:31 と 18:32 に配信された。12/27 18:33 に確認。GitHub から見えるデプロイは 8:06 のあとにない。原因は分かっていない。#1287、#1289）。**PR #1301（#1288）が 12/28 1:38 に main に入ったあとは、4 時間で動いている**（`/status` の `cooldownSec` が `14400` で、配信の記録の行にも `cooldownSec=14400` と出る。レビュー担当あての配信は 12/28 の 5:25、9:25、13:25、17:25、実装担当あては 4:13、9:17、13:17、17:17。12/28 18:20 に確認） | D-105、D-115、D-118、D-288、D-392、PR #255、PR #1272、PR #1301、#1287 | 12/28 |
| ChatGPT のコネクター「OpenUT handoff events」と、イベントで起動するタスク 2 つ（実装、レビュー） | 動作確認済み（12/3 も、ラベルで実装とレビューが起動している）。タスクの指示文を main の `claude-runner.md` の文に差し替えたことは、報告済み（代理投稿。指示文そのものは PM から読めない） | D-105、#307 の 12/3 のコメント | 12/3 |
| 起動用の PR（#1）で起動する古いタスク | 失効（使わない。D-105） | `roles/README.md` の 3 章 | 12/2 |
| ドキュメント担当を PC で動かす設定（Antigravity の CLI、タスク スケジューラ。`tools/docs-runner/`） | 失効（クラウドの方式に置き換えた。残りの設定は頼まない。`tools/docs-runner/` は DA-6 で消す。#474。PC に済んだ分が残っているかは未確認） | D-113、D-140、D-144、D-186、#224 | 12/4 |

## オーナーの PC（デスクトップ。実機とログのある PC）

PM は、デスクトップの Claude のアプリに `C:\UTLogs` をつないでもらった回でだけ読める。ラップトップがつながった回では読めない。

| 対象 | 状態 | 根拠 | 確かめた日 |
|---|---|---|---|
| `C:\OpenUT-test`（成果物を展開する場所） | 動作確認済み。入っているビルドは、12/5 の夕方の時点で `4527269`（オーナーの報告と、アプリのログ・ドングルの記録の時刻） | #376、`docs/research/findings-2026-12-05-evening.md` | 12/5 |
| OpenUT の SteamVR ドライバーの登録（`openut driver register`） | 動作確認済み（11/29 から SteamVR に OpenUT のデバイスが出ている） | #120、#220、#267 | 12/2 |
| VIVE Hub の SteamVR ドライバーの入り切り（`openut driver hub-off`・`hub-on`） | 動作確認済み（12/1 に、切ると OpenUT の 3 台だけが出て、入れると元に戻った）。いまどちらになっているかは未確認（`openut driver status` で分かる） | #220、D-90 | 12/1 |
| ログの収集（`C:\UTLogs\Collect-UTLogs.cmd`。VIVE Hub のログと、トラッカーの中のログ） | 動作確認済み（1 台ずつつなぐ流れ）。2 台以上をつないだままの流れは未確認 | `history/STATUS-until-2026-12-03.md` の「ログの収集」 | 12/1 |
| マップ入りの束の取り出し（`C:\UTLogs\Collect-UTMap.cmd`。トラッカーの中のログと、マップ。置く場所は `C:\UTMaps` と `C:\UTLogs\<日時>_map`） | 動作確認済み（12/13 に 1 台、12/14 に 3 台。v1）。12/15 に、マップ入りの束を取り出しのあとに消す形に直した（v2。実行はまだ。直す前のものは `Collect-UTMap.v1.ps1`）。当面、利用のたびに `Collect-UTLogs.cmd` の代わりに使う。12/25 に、束ができるのを待つ時間の上限を 10 分から 30 分に延ばした（v3。直す前のものは `Collect-UTMap.v2.ps1`。12/24 の夜に、約 1.7 GB の束が 12 分の待ちに間に合わなかったため） | D-317、D-320、D-324、#982 の C | 12/25 |
| VIVE Hub の電源周波数の設定（50 Hz） | 存在確認済み（VIVE Hub のログの `Camera frame rate: 50`。OpenUT は、設定がなければこの値を引き継ぐ） | `settings-power.md` の 3.1（11/23〜28 のログ） | 11/28 |
| VIVE Hub の Ultimate Tracker のランタイムの版 | 1.2.7 Beta（12/4 の 2 時ごろに、オーナーが 1.2.5 から更新した。報告済み。ベータをやめたときに 1.2.5 へ戻るかは未確認） | #387、D-173、PR #436 | 12/4 |
| `C:\UTLogs\OpenUT\run-velocity.toml`（#317 用の設定） | 失効（#317 を取り下げた。#376 の用意で、`velocity.toml` と `velocity-angular.toml` を作る） | #317、#376 | 12/3 |
| `C:\UTLogs\OpenUT\velocity.toml`（速度を渡す設定）、`C:\UTLogs\OpenUT\setup.toml`（速度を渡す設定と、`[setup]` の `camera_axis = '-Y'`。#376 の S 用） | 存在確認済み（`velocity.toml` は 12/5 の昼にオーナーが使った。`setup.toml` は 12/5 に PM が置いた。K6-8〔#525〕が入ったビルドでは、`camera_axis` の行は要らなくなるが、あっても同じ） | #376 | 12/5 |
| USB の取り込み（Wireshark と USBPcap。ドングルだけ。`C:\UTLogs\usb`） | 動作確認済み（12/4 に起動と終了、12/5 に電源を切って入れ直すあいだを取り込んだ） | D-173、`docs/research/findings-2026-12-05-noon.md` | 12/5 |
