# セキュリティのアラートの監視（security-alerts）

GitHub の Code Scanning のアラートを、仕組み（GitHub Actions）が数えて、増えたときに PM に知らせる形の設計。あわせて、PR のレビューで Code Scanning の指摘と依存の変更を見るときに読むもの、PM がアラートを片づけるときの流れの案を書く。アプリではなく、開発の道具。最終更新: 2026-12-04（PR #444 のレビュー〔1 回目〕の指摘で、公開に書くものを D-160 の範囲〔件数と深刻度〕と時刻にし、アラートの番号と言語の名前を書かない形に、新しく開いたものを深刻度ごとの件数と作られた時刻で見分ける形に〔2.1〕、知らせの書き込みの順に〔2.5〕、スキャンの様子を CodeQL の main の最後の実行とそのジョブで見る形に〔2.3〕直した。3.2 の判定の書き方を D-160 の範囲に直し、番号を公開に書くかを PM の判断〔SA-Q1〕にした）。その前は 2026-12-04（#395。最初の版）。

## 0. 決まっていること

- **D-160**（#395 の PM のコメント。12/3）: Dependabot の未解決のアラートは、PM が毎回の回で読む（`roles/pm.md` の 5）。Code Scanning のアラートは、PM の回の権限では読めない（403）ので、仕組み（`security-events: read`）で main の未解決の件数を読み、増えたときに `role:pm` の Issue で知らせる。**公開の Issue に書くのは、件数と深刻度まで**（直っていない指摘の中身を書かない）。中身は、権限のある担当（レビュー担当。権限がなければ、オーナーの PC につながった回の PM）が読む。深刻なアラートが出たら、PM が順番を上げる。
- #395 の範囲: 読めないこと・スキャンが動いていないことを「アラートなし」と区別する。新しいものと開き直されたものを拾う。誤検知は理由を記録し、警告を消すことを目的にしない。アラートの一括の dismiss と、無条件の自動マージはしない。Secret Scanning は対象外（既存の検査は止めない）。#395 の「アラートの種別・ID で重なりを避ける」は、公開の場に番号を書くかどうかに関わるので、PM が決める（SA-Q1。4 章）。**この設計の仕組み（2 章）は、番号を公開に書かずに動く形にした**。
- 共通の決まり: `docs/project/PAUSED` があるあいだは何もしない。PR のコードを動かさない（既定のブランチのスクリプトだけを動かす。`handoff.yml` と同じ）。秘密の値を使わない（ジョブのトークンだけ）。

## 1. いまの状態（12/4 3:00〜4:00 JST に設計担当が読んだ）

| 対象 | 状態 | 読み方 |
|---|---|---|
| Code Scanning の設定 | 既定の設定（default setup）。`state: configured`、言語は actions・csharp・javascript-typescript・rust、`query_suite: default`、`schedule: weekly`（12/2 16:42 JST に更新） | `GET /repos/Rytaryu/OpenUT/code-scanning/default-setup`（設計担当のセッションの権限で 200） |
| Code Scanning の解析のワークフロー | 動的なワークフロー `CodeQL`（`path` は `dynamic/github-code-scanning/codeql`。ワークフローの一覧に出る）。main へのプッシュと PR のたびに動き、成功している。main の回は `head_branch` が `main`、題が `Push on main`。PR の回は `head_branch` が `refs/pull/<番号>/head`。main の完了した実行は、12/1 14:32〜12/4 3:29 JST に 154 回（1 日に 60 回ほど）。最新の main の実行のジョブは 4 つ（`Analyze (csharp)`、`Analyze (javascript-typescript)`、`Analyze (actions)`、`Analyze (rust)`。設定の言語の数と同じ）で、どれも成功 | `GET /repos/Rytaryu/OpenUT/actions/workflows`、`.../actions/workflows/<id>/runs?branch=main&status=completed`、`.../actions/runs/<id>/jobs`（設計担当のセッションの権限で 200） |
| PR ごとの結果 | アプリ `github-advanced-security` のチェック `CodeQL` が、PR の最新のコミットに付く。新しいアラートがなければ `success`（題は `No new alerts in code changed by this pull request`）。PR #295 では `failure`（題は `1 new alert including 1 high severity security vulnerability`、注記 1 件） | `GET /repos/Rytaryu/OpenUT/commits/<SHA>/check-runs?check_name=CodeQL`（設計担当のセッションの権限で読めた） |
| main の未解決のアラート | **読めない**（`Resource not accessible by integration`、403）。設計担当のセッションも、PM の回と同じ | `GET /repos/Rytaryu/OpenUT/code-scanning/alerts` |
| 解析の一覧 | **読めない**（403。アラートの一覧と同じ）。この設計では使わない（2.3 の 2） | `GET /repos/Rytaryu/OpenUT/code-scanning/analyses` |
| 依存の変更の比べ（dependency review） | 読める（200）。12/3 の `Cargo.lock` の変更（ワークスペースの中のクレートを 1 つ足しただけ）では空の配列だった。外のクレートを足した変更で、Rust の依存が出るかは**未確認** | `GET /repos/Rytaryu/OpenUT/dependency-graph/compare/<base>...<head>` |
| Dependabot の更新の PR | これまで 0 本（Dependabot の作った PR はない）。動的なワークフロー `Dependency Graph` は動いている | `GET /repos/Rytaryu/OpenUT/pulls?state=all` |

### 1.1 権限と問い合わせ（GitHub の公式の文書。12/4 に設計担当が読んだ）

- アラートの一覧（`GET /repos/{owner}/{repo}/code-scanning/alerts`）に要る GitHub App の権限は「Code scanning alerts」の read（https://docs.github.com/en/rest/authentication/permissions-required-for-github-apps）。
- ワークフローのジョブのトークン（`GITHUB_TOKEN`）では、`permissions` の `security-events` が「Work with GitHub code scanning alerts」、`actions` が「Work with GitHub Actions」。Dependabot のアラートは別の `vulnerability-alerts`（read だけ）（https://docs.github.com/en/actions/reference/workflows-and-actions/workflow-syntax の `permissions`）。
- アラートの一覧の問い合わせ（https://docs.github.com/en/rest/code-scanning/code-scanning）: `state`（`open`・`closed`・`dismissed`・`fixed`）、`ref`（`refs/heads/<ブランチ>`。省くと既定のブランチ）、`sort`（`created`・`updated`。既定は `created`）、`direction`（既定は `desc`）、`per_page`（最大 100）、`page`。403 は「GitHub Advanced Security が有効でない」、404 と 503 もある。アラートの欄: `number`、`created_at`（必ずある）、`state`（`open`・`dismissed`・`fixed`・`null`）、`fixed_at`、`dismissed_at`、`rule`、`tool` など。
- アラートの深刻度は 2 つの欄: `rule.security_severity_level`（`low`・`medium`・`high`・`critical`・`null`。セキュリティのルールだけ）と `rule.severity`（`none`・`note`・`warning`・`error`・`null`）。
- ワークフローの実行の一覧（`GET /repos/{owner}/{repo}/actions/workflows/{workflow_id}/runs`）: `branch`、`status`（`completed` など）、`per_page`（最大 100）、`page`。読める人は「レポジトリを読める人」。**並びの順は文書に書かれていない**（12/4 に読んだ一覧は、新しい順だった）。ジョブの一覧（`GET /repos/{owner}/{repo}/actions/runs/{run_id}/jobs`）: `filter`（既定は `latest`〔最後のやり直しのジョブだけ〕）、`per_page`（最大 100）、`page`。ジョブの `conclusion` は `success`・`failure`・`neutral`・`cancelled`・`skipped`・`timed_out`・`action_required`・`null`（https://docs.github.com/en/rest/actions/workflow-runs、https://docs.github.com/en/rest/actions/workflow-jobs）。
- `code_scanning_alert` は、ワークフローを起こすイベントにない（https://docs.github.com/en/actions/reference/workflows-and-actions/events-that-trigger-workflows）。`workflow_run` は、ワークフローのファイルが既定のブランチにあるときだけ起きる。動的なワークフロー（`CodeQL`）の完了で `workflow_run` が起きるかは、文書に書かれていない（**未確認**）。`schedule` は、混んでいると遅れたり落ちたりする。
- **確かめていないこと**: ジョブのトークンに `security-events: read` を付けて、このレポジトリのアラートの一覧が 200 で読めるか（文書の権限の表からは読める見込み。SA-1 の最初の実行で分かる。2.6）。

## 2. Code Scanning の監視（SA-1）

### 2.1 全体の流れ

```
6 時間ごと（schedule） ──────────────────┐
CodeQL の完了（workflow_run。未確認） ───┼─> security-alerts.yml（同時に 1 つだけ）
監視のファイルが main に入った時 ────────┤      1. PAUSED を見る
手で起こす（workflow_dispatch） ─────────┘      2. main の未解決のアラートを、全部のページ読み、
                                                   深刻度ごとに数える
                                                3. CodeQL の main の最後の実行と、そのジョブを読む
                                                   （スキャンが動いているか）
                                                4. 状態の Issue の本文から、前回の状態を読む
                                                5. 知らせることがあれば、コメント → role:pm の順に行う
                                                6. 本文を書き換える。5 が両方とも済んだときだけ、
                                                   本文の「知らせ済み」を進める（2.5）
```

- 状態は、**1 つの Issue（状態の Issue）の本文**に置く。仕組みが本文を書き換え、知らせるときはコメントを書いて `role:pm` を付ける。Issue を知らせのたびに立てない（重なりを避け、PM がいつでも 1 か所で、いまの件数を見られるようにする）。
- **公開の Issue とログに書くのは、件数、深刻度、時刻だけ**（D-160。2.4、2.8）。アラートの番号も書かない。番号から中身は分からないが、D-160 の範囲の外なので、広げるかは PM が決める（SA-Q1）。

**新しく開いたアラートの見分け**（番号を使わない）:

- 本文の `data` の行に、**知らせ済みの基準**を置く: 深刻度ごとの未解決の件数 O_ack と、その件数を読んだ時刻 W（2.3 の 1 の読んだ時刻）。PM に知らせ終えた（または、知らせることがなかった）回の値。
- 今回の深刻度 b ごとに、次の 2 つを数える。
  - 新しく作られたもの new_b: 今回の未解決のうち、`created_at` が W より後のもの。
  - 件数の増え: O_b − O_ack_b。
- **新しく開いたもの** N_b = max(new_b, O_b − O_ack_b, 0)。どれかの深刻度で N_b > 0 なら知らせる（2.5 の 1）。N_b は「少なくとも」の数（直ったものと開いたものが同じ回にあると、件数の増えは打ち消されるため）。
- これで拾えるもの:
  - 1 件が直って 1 件が増えた（同じ深刻度）: 件数は変わらないが、増えた 1 件の `created_at` が W より後なので、new_b = 1。
  - 閉じたあと開き直されたもの（reopened）: `created_at` は古いが、件数が増える。
  - 初めて読めた回（基準がない）: O_ack = 0、W はないものとして、いまの未解決をすべて数える（#395 の「初回に既存分も取り込む」）。
- 件数が減っただけの回は知らせず、基準を今回の値に進める（減ったあとの開き直しを、次の回で件数の増えとして拾うため）。
- **拾えないもの**: 同じ深刻度で、1 件が開き直され、別の 1 件が閉じたのが、同じ回のあいだ（多くて 6 時間。`workflow_run` が起きれば、main の解析 1 回ぶん）。直ったアラートが開き直されるのは、同じ問題が PR で入り直したときで、そのときは PR のチェック `CodeQL` が新しいアラートとして示し、レビュー担当が見る（3.1）。dismiss したものの開き直しは、権限のある人の手の操作。どちらも、件数の欄（本文）には出る。
- **ほかの案と、採らない理由**:
  - 番号の集まりを本文に置く（最初の版）: D-160 の範囲の外（PR #444 のレビュー〔1 回目〕の [必須] 1）。PM が範囲を広げたら、この形に替える（SA-Q1）。
  - 番号の集まりのハッシュを置く: 番号は小さな整数なので、総当たりで戻せる。番号を書くのと変わらない。
  - 番号の集まりを公開でない場所に置く: Actions のキャッシュは、フォークからの PR の実行が既定のブランチのキャッシュを読めるので、公開でないとは言えない。Secrets や Variables は、ジョブのトークンでは書けない（オーナーの作業が要る）。

### 2.2 ワークフロー（`.github/workflows/security-alerts.yml`）

- **起こすもの**:
  - `schedule`: 6 時間ごと（`'37 3,9,15,21 * * *'`。12:37 JST の回が、PM の 13:07 の回の前に入る）。`handoff.yml` の 1 時間ごとの見直しは、まばらにしか動いていない（`ENVIRONMENT.md`）ので、1 日に 1 回は動くように、回数を多めにする。
  - `workflow_run`: `workflows: [CodeQL]`、`types: [completed]`。ジョブの条件で、`github.event.workflow_run.head_branch == 'main'` の回だけにする（1 の表）。動的なワークフローで起きるかは未確認（1.1）。起きなくても、`schedule` で 6 時間以内に拾う。
  - `push`: `branches: [main]`、`paths` に `.github/workflows/security-alerts.yml` と `.github/scripts/security-alerts*.mjs`。監視のファイルが main に入ったら、すぐ 1 回動いて、読めるかが分かる（2.6）。
  - `workflow_dispatch`: 入力 `dry_run`（既定 `false`）。`true` のときは、読むだけで、Issue を書かない（行うことをログに出す）。
- **権限**（ジョブに付ける。いちばん小さく）: `contents: read`（スクリプトを取り出す）、`security-events: read`（アラートを読む）、`actions: read`（CodeQL の実行とジョブを読む。2.3 の 2）、`issues: write`（状態の Issue を書く）。ほかは付けない（`vulnerability-alerts` も付けない。2.7）。
- **同時に 1 つ**: `concurrency: { group: security-alerts, cancel-in-progress: false }`（ジョブに付ける）。
- **手順**: `actions/checkout@v7`（`ref` は既定のブランチ、`sparse-checkout` は `.github/scripts` と `docs/project`。PAUSED を見るため）、`actions/setup-node@v7`（Node 22）、`node .github/scripts/security-alerts.mjs`。環境変数は `GITHUB_TOKEN`、`REPO`、`DRY_RUN`。外部のパッケージを足さない（Node 22 の標準ライブラリだけ。`handoff.mjs` と同じ）。使うアクションは、いまのワークフローと同じ `actions/*` の版だけ。
- **ログ**: Actions のログは公開される。ログに出すのは、件数、深刻度ごとの数、時刻、HTTP の状態、ジョブの数だけ（2.4 の「書かないもの」と同じ決まり）。

### 2.3 読むもの

1. **未解決のアラート**: `GET /repos/{repo}/code-scanning/alerts?state=open&ref=refs/heads/main&per_page=100&page=N`。`page=1` から、返った件数が 100 より少なくなるまで読む（`--paginate` や `Link` の見出しに頼らない。どの担当の手順とも同じ）。ツールで絞らない（CodeQL のほかのツールが足されても数える）。10 ページ（1000 件）を超えたら、読めなかったことにする（理由「多すぎる」）。
   - 使う欄は、`created_at`、`rule.security_severity_level`、`rule.severity` だけ。`created_at` が読めないものは、新しく作られたものに数える（多めに知らせる側）。
   - **読んだ時刻** R: 1 ページ目の応答の `Date` の見出し（GitHub の時計。`created_at` とくらべるため）。読めなければ、ジョブの時計。
2. **スキャンの様子**（CodeQL の main の最後の実行）:
   1. ワークフローの一覧 `GET /repos/{repo}/actions/workflows?per_page=100&page=N`（返った件数が 100 より少なくなるまで）から、`path` が `dynamic/github-code-scanning/codeql` のものを探す。
   2. その実行の一覧 `GET /repos/{repo}/actions/workflows/{id}/runs?branch=main&status=completed&per_page=100&page=1`。1 ページだけ読み、`created_at` が新しい順に並んでいることを確かめて（並びの順は文書にない。1.1）、先頭を「最後の実行」とする。並んでいなければ「分からない」。
   3. 最後の実行のジョブ `GET /repos/{repo}/actions/runs/{run_id}/jobs?filter=latest&per_page=100&page=N`。返った件数が 100 より少なくなるまで、全部のページを読む（5 ページを超えたら「分からない」）。
   - **解析の一覧（`code-scanning/analyses`）を使わない理由**: 解析は main の実行 1 回に言語の数だけ増え（いまは 1 日に 240 件ほど。1 の表）、新しい順のページで、どの言語の最後の解析かを確かめるには、全部を読むしかない（言語の一覧〔`default-setup`〕は、ジョブのトークンでは読めない「Administration」の権限が要る）。1 ページだけ読むと、2 ページ目より後にしかない言語の止まりを見落とす（PR #444 のレビュー〔1 回目〕の [必須] 3）。既定の設定の main の実行は、設定した言語ごとにジョブを 1 つ持つ（12/4 に読んだ最後の実行で 4 つ。設定の言語の数と同じ。毎回そうかは SA-U6）ので、最後の実行のジョブを全部読めば、どの言語も、最後の解析が成功したかが分かる。読む回数は、多くて 1 + 1 + 5 回。
   - 言語を設定から外すと、その言語のジョブは最後の実行に出なくなる。これは止まりではないので、知らせない（設定を変えられるのはオーナーだけ）。
3. **状態の Issue**: 本文に、印 `<!-- openut-code-scanning:state -->` があり、作った人が `github-actions[bot]` の Issue（開いているものだけ）。2 つ以上あれば、いちばん古いものを使い、ほかはさわらない（ログに 1 行）。なければ、書く回で作る（2.5）。Issue の一覧は `GET /repos/{repo}/issues?state=open&creator=github-actions%5Bbot%5D&per_page=100&page=N` を読み、本文の印で見分ける。**Issue の一覧か本文が読めなかった回は、ないものとして作り直さず、何も書かずにジョブを失敗で終える**（前回の状態を失って、すべてを知らせ直したり、状態の Issue が 2 つになったりしないため）。

**スキャンの様子の区分**:

| 区分 | 当たるとき |
|---|---|
| 動いている | 最後の実行が 9 日（仮）より新しく、その `conclusion` が `success`、ジョブが 1 つ以上あり、どのジョブの `conclusion` も `success` |
| 動いていない | `CodeQL` のワークフローがない。main の完了した実行がない。最後の実行が 9 日より古い。最後の実行の `conclusion` が `success` でない。ジョブが 0 個。`success` でないジョブがある（`skipped`・`null` を含む） |
| 分からない | 2 の 1〜3 のどれかが読めない（403・404・5xx・通信の失敗・JSON でない・配列でない）。実行の一覧が新しい順に並んでいない。ジョブが 5 ページを超えた |

- 9 日（`STALE_SCAN_DAYS`。仮）: 既定の設定の定期のスキャンは 1 週間ごと（`schedule: weekly`）で、main へのプッシュでも動く。1 週間に 2 日の余裕を足した。

**読めなかったときの見分け**（「アラートなし」にしない）:

| 何が起きたか | 区分 | 知らせ済みの基準 |
|---|---|---|
| アラートの一覧が 403（権限がない、Advanced Security が有効でない） | 読めない（権限） | 変えない |
| アラートの一覧が 404 | 読めない（見つからない。Code Scanning が切られた見込み） | 変えない |
| アラートの一覧が 5xx、通信の失敗、時間切れ、JSON でない、配列でない | 読めない（一時） | 変えない |
| 1000 件を超えた | 読めない（多すぎる） | 変えない |
| アラートの一覧は読めたが、スキャンの様子が「分からない」 | 件数は使う。本文に「スキャンの様子が分からないので、0 件でも安全とは言えない」と書く | 2.5 のとおり |
| アラートの一覧は読めたが、スキャンが「動いていない」 | 件数は使う。本文に「スキャンが動いていないので、0 件でも安全とは言えない」と書く | 2.5 のとおり |

### 2.4 状態の Issue の中身

- **題**: `Code Scanning のアラート（仕組みが数える）`。ラベルは、ふだんは付けない（だれの番でもない）。知らせるときに `role:pm`。
- **本文**（仕組みが書くのは、2 つの印のあいだだけ。そのあとの部分は、PM が判定を書く場所で、仕組みは変えない）:

```
<!-- openut-code-scanning:state -->
Code Scanning の main の未解決のアラートを、仕組み（`.github/workflows/security-alerts.yml`）が数えて、この部分を書き換えます。ここと Actions のログに書くのは、件数、深刻度、時刻だけです。アラートの中身（ルール、場所、説明）と番号は書きません。中身は、権限のある人が Security のタブで読みます（D-160）。

- 最後に読めた時刻: 2026-12-04 12:37 JST
- main の未解決: 3 件（critical 0、high 1、medium 1、low 0、error 0、warning 1、note 0、そのほか 0）
- 最後に知らせた・数え直した時刻: 2026-12-04 12:37 JST（このあとに新しく開いたものを、次の回で知らせます）
- スキャン: 動いている（CodeQL の main の最後の実行: 12/04 12:29 JST。ジョブ 4 個とも成功）
- 読めなかった回: なし

<!-- openut-code-scanning:data {"v":2,"ack":{"at":"2026-12-04T03:37:12Z","open":{"critical":0,"high":1,"medium":1,"low":0,"error":0,"warning":1,"note":0,"other":0}},"lastOk":"2026-12-04T03:37:12Z","failSince":null,"failNotified":false,"scan":{"state":"ok","okAt":"2026-12-04T03:37:12Z","since":null,"notified":null}} -->
<!-- openut-code-scanning:end -->

## 判定（PM が書く。仕組みは変えない）
```

- **深刻度の数え方**（8 つの区分）: `rule.security_severity_level` が `critical`・`high`・`medium`・`low` なら、その区分。なければ `rule.severity` が `error`・`warning`・`note` なら、その区分。どれでもなければ（`none`、`null`、知らない値）「そのほか」（`other`）。API から来た知らない文字列を、そのまま書かない。
- **書かないもの**: アラートの番号、ルールの ID と名前、説明、ファイルと行、メッセージ、コードの抜き出し、修正の案、ツールの名前、言語（スキャンのジョブの名前）、実行の番号。スキャンの様子は、時刻と、ジョブの数と、成功でないジョブの数だけを書く（どの言語かは、権限がなくても、Actions の `CodeQL` の実行の画面で見られる）。
- **`data` の行**（仕組みが次の回にくらべるためのもの。件数と時刻だけ）:
  - `ack`: 知らせ済みの基準（2.1）。`at` は W、`open` は深刻度ごとの O_ack。
  - `lastOk`: アラートの一覧を最後に読めた時刻。`failSince`: 読めない続きが始まった時刻。`failNotified`: その続きを知らせ終えたか。
  - `scan`: `state`（`ok`・`bad`・`unknown`）、`okAt`（最後に「動いている」だった時刻）、`since`（「動いている」でない続きが始まった時刻）、`notified`（その続きで知らせ終えた区分。`null`・`bad`・`unknown`）。
  - 読めない・壊れているとき（JSON でない、`v` が 2 でない、欄の型が違う）は、前回の状態がないものとして扱う（基準がないので、いまの未解決をすべて新しく開いたものとして知らせる。見落とすより、多めに知らせる側）。最初の版の `v: 1`（番号の集まり）も、同じく前回の状態がないものとして扱う。
- 状態の Issue は閉じない（PM が閉じると、次の回に新しい Issue ができ、基準がないので、いまの未解決をすべて知らせ直す）。
- 本文を書き換えるのは、書く中身（`data` の行を含む）が前と違うときだけ（読めた回は、時刻が変わるので、ふつうは毎回書き換える）。書く直前に本文を読み直し、2 つの印のあいだだけを差し替える（PM が同じときに判定を書いても消さない）。

### 2.5 知らせる時（コメントと `role:pm`）

知らせるのは、次の 3 つのときだけ。どれも、状態の Issue にコメントを 1 つ書き、`role:pm` を付ける（ほかの `role:*` が付いていれば外す。状態の Issue は PM のもの）。1 回の実行で、コメントは多くても 1 つ（当てはまるものを 1 つのコメントにまとめる）。

1. **新しく開いたアラート**: どれかの深刻度で N_b > 0（2.1）。
   - コメント: 「未解決のアラートが新しく開きました（少なくとも 2 件。high 1、medium 1）。main の未解決は、合わせて 3 件です。中身は Security のタブで読んでください。」。N_critical + N_high > 0 なら、1 行目を「深刻なアラート（critical・high）が増えました」にする（D-160 の「順番を上げる」の手がかり）。
2. **読めない状態が続く**: 読めない回が、最後に読めた時刻（`lastOk`）から 26 時間（`READ_FAIL_NOTIFY_HOURS`。仮。6 時間ごとの回の 4 回ぶんと余裕）を超えて続いた。または、**一度も読めたことがない**（状態の Issue がない、`lastOk` がない）回で読めなかった（最初の実行での権限の問題を、すぐ知らせるため）。`failNotified` が `false` のときだけ。
   - コメント: 「Code Scanning のアラートを読めません（HTTP 403。権限がない見込み）。この間のアラートは、0 件ではなく、分かりません。」。区分（2.3 の表）と、最初に読めなかった時刻を書く。
   - 読めたら、`failSince` と `failNotified` を戻し、本文の「読めなかった回」を「なし」にする（読めるようになったことは、コメントしない）。
3. **スキャン**:
   - 「動いていない」で、`scan.notified` が `bad` でない（続きの中で 1 回。「分からない」で知らせたあとに「動いていない」になったときも、もう一度知らせる）。コメント: 「Code Scanning のスキャンが動いていない見込みです（CodeQL の main の最後の実行が 12 日前）。未解決の件数が少なく見えている恐れがあります。」（成功でないジョブがあれば「ジョブ 4 個のうち 1 個が成功していません」）。
   - 「分からない」で、`scan.notified` が `null`、かつ、最後に「動いている」だった時刻（`scan.okAt`）から 26 時間を超えた（一度も「動いている」でなかったら、すぐ。`actions: read` の権限の問題を、すぐ知らせるため）。コメント: 「Code Scanning のスキャンの様子が分かりません（HTTP 403）。未解決の件数が少なく見えている恐れがあります。」。
   - 「動いている」に戻ったら、`scan.since` と `scan.notified` を戻す（コメントしない）。
- 知らせないもの: アラートが閉じた（直った、dismiss された）。件数が減った。何も変わらない。読めない回、スキャンが「分からない」回が 26 時間より短い（本文だけを直す）。
- コメントの最後の 2 行は、知らせの印 `<!-- openut-code-scanning:notice <鍵> -->` と、`— Code Scanning の監視（GitHub Actions。docs/design/security-alerts.md）`。**鍵**は、そのコメントで知らせるものを表す JSON（件数と時刻だけ）: 1 なら `{"alerts":{"since":<ack.at>,"open":<今回の深刻度ごとの件数>}}`、2 なら `{"fail":<lastOk>}`、3 なら `{"scan":[<区分>,<scan.since>]}`。当てはまるものを 1 つの JSON にまとめ、欄の順を決めて書く（同じ知らせなら、同じ文字列になる）。

**書き込みの順**（知らせが途中で失敗しても、次の回で知らせ終える。PR #444 のレビュー〔1 回目〕の [必須] 2）:

1. 読む（2.3）。今回の値と、前回の `data` から、知らせるもの（上の 1〜3）と鍵を決める。
2. 知らせるものがあれば:
   1. 状態の Issue のコメント（`github-actions[bot]` が書いたもの）を、返った件数が 100 より少なくなるまで読み（10 ページまで）、同じ鍵の知らせの印があるかを見る。**あれば、コメントを書かない**（前の回が、コメントのあとに失敗した）。10 ページを超えたら、ないものとして書く（重なっても、落とさない側）。
   2. なければ、コメントを書く。
   3. `role:pm` を付け、ほかの `role:*` を外す（付いていても、付け直しで害はない）。
3. 本文を書き換える（2.4）。**2 の 2 と 3 が両方とも済んだ（または、2 の 1 でコメントがあった）ときだけ**、知らせたものを「知らせ済み」に進める: 1 なら `ack` を今回の値（`at` は R、`open` は今回の件数）に、2 なら `failNotified` を `true` に、3 なら `scan.notified` をその区分に。どれかが失敗したら、知らせ済みを進めずに、ほかの欄（`lastOk`、`failSince`、`scan` の `state`・`okAt`・`since`、本文の表示）だけを書く。
   - 1 に当たらない回（N_b がどれも 0）で、アラートの一覧が読めたときは、`ack` を今回の値に進める（2.1 の「件数が減っただけの回」）。
4. 2 か 3 のどこかが失敗したら、書けるところまで書いたあと、ジョブを失敗で終える。

- これで、次の回は次のようになる（同じ値が読めたとき）:
  - コメントが失敗した → 知らせ済みが進んでいないので、同じ鍵で、もう一度知らせる。
  - コメントは書けたが、ラベルが失敗した → 同じ鍵の印のあるコメントがあるので、コメントを書かずに、ラベルを付けて、知らせ済みを進める。
  - コメントもラベルも済んだが、本文の書き換えが失敗した → 同じく、コメントを書かずに、ラベルを付け直して、知らせ済みを進める（そのあいだに PM が `role:pm` を外していると、もう一度付く。知らせが落ちるより、こちらを採る）。
  - 失敗の回とのあいだに件数が変わった → 鍵が違うので、新しいコメントを書く（前の知らせを含む）。
- 同じ値の知らせを、あとで正しく、もう一度出すとき（例: 増えて知らせ、減って基準が進み、また同じ件数に増えた）は、`ack.at` が進んでいるので鍵が違い、2 の 1 で前のコメントに当たらない。
- 状態の Issue がないときは、読めた回でも読めなかった回でも、作ってから書く（`dry_run` を除く）。作るのに失敗したら、ジョブを失敗で終える（次の回が、作るところからやり直す）。
- `dry_run` のときは、作る・書き換える・コメントする・ラベルを付ける、をせずに、行うことをログに出す（中身は 2.2 のログの決まりのとおり）。
- ジョブの結果: 読めなかった回と、2・3 のどこかが失敗した回は、失敗で終える（Actions の一覧で赤く見える）。それ以外は成功（アラートがあっても成功。アラートの有無で CI を止めない）。

### 2.6 最初の実行（読めるかの確かめ）

- SA-1 が main に入ると、`push` の起こすもので 1 回動く。
  - 読めた → 状態の Issue ができ、いまの未解決が「新しく開いた」として `role:pm` で知らされる（0 件なら、知らせない。本文だけ）。PM は、`ENVIRONMENT.md` に「Code Scanning の監視（`security-alerts.yml`）: 動作確認済み」を足す。
  - アラートの一覧が 403 で読めない → 状態の Issue ができ、2.5 の 2 で `role:pm` に知らされる。PM は、README の 8 章の「頼む前に確かめる」を済ませてから、手段を決める。候補: (a) オーナーに、Security のタブで Code Scanning が有効のままかの確認を頼む（403 は「Advanced Security が有効でない」ときにも返る。1.1。状態の確認で、設定のやり直しは頼まない）。(b) 読むためだけの GitHub App（「Code scanning alerts」の read だけ）を作り、その鍵でトークンを作る（`openut-docs` と同じやり方。`docs-agent.md`）。(c) 監視をやめ、オーナーの PC につながった PM の回で Security のタブを見る（いまの形のまま）。どれを採るかは PM が決める（費用がかからず、オーナーの作業が少ない順に見る）。
  - スキャンの様子だけが読めない（`actions: read` の問題の見込み）→ 2.5 の 3 の「分からない」で、すぐ知らされる。PM は、Actions のログの HTTP の状態を見て、ワークフローの権限を直す追補を頼む。
- `workflow_run` が動的なワークフローで起きるかは、main へのマージのあと、CodeQL の完了から数分のうちに `security-alerts` の実行があるかで分かる（Actions の一覧の `event=workflow_run`）。起きなければ、`workflow_run` を外す追補を出すか、そのままにする（害はない）。

### 2.7 作らないもの

- **Issue を、アラートごとに立てる仕組み**: 中身を書けない Issue が増えるだけで、片づけるには、結局、権限のある人の判定が要る。仕組みは 1 つの Issue で知らせ、直す Issue は PM が判定のあとに立てる（3.2）。
- **アラートの dismiss、PR の自動の作成や修正**: 書き込みの権限（`security-events: write`）を付けない。#395 の「一括の dismiss をしない」「警告を消すこと自体を目的にしない」。
- **PR のマージを、Code Scanning の結果で止める仕組み**（`handoff.mjs` の条件に足すこと）: 誤検知の判断に根拠が要り（PR #295）、機械では決められない。PR の結果はレビュー担当が見て（3.1）、取りこぼしは main の監視が 6 時間以内に拾う。取りこぼしが続くようなら、PM が、`handoff.mjs` の条件に「チェック `CodeQL` が `failure` の PR は、オーナーの `マージの条件を確認: OK` がなければマージしない」を足す追補を頼む。
- **Dependabot のアラートの監視**: PM の回が読める（D-160）。仕組みに `vulnerability-alerts: read` を足せば同じ Issue で数えられるが、いまは要らない。PM の回が読めなくなったら、同じ形で足す（2.3 の読み方と 2.5 の知らせ方を、別の印の部分で行う）。
- **Secret Scanning**: #395 の範囲の外。

### 2.8 危険と戻し方

- 起こりうること: 状態の Issue に、知らせのコメントが多く付く（読めない状態が、直ったり戻ったりを繰り返す。途中で失敗した回のあとに、件数が変わり続ける）。戻し方: ワークフローを Actions の画面で止める（`Disable workflow`。オーナーか PM）か、`docs/project/PAUSED` を置く。
- 公開の範囲: 状態の Issue、コメント、Actions のログには、件数、深刻度、時刻、HTTP の状態、ジョブの数だけが出る（D-160 の「件数と深刻度まで」と、仕組みが読んだ時刻。2.4 の「書かないもの」）。アラートの番号、言語、実行の番号は出さない。テストで確かめる（SA-1 の受け入れ条件の (6)）。
- 権限: 読む権限と、Issue を書く権限だけ。PR のコードは動かさない。秘密の値は使わない。

## 3. 手順書に入れる案（PM が `roles/review.md`・`roles/pm.md` に入れる。D-160 の 3）

設計の範囲の外（手順書は PM のもの）なので、案として書く。

### 3.1 レビュー担当: PR の Code Scanning と依存の変更

1. **Code Scanning のチェック**: PR の最新のコミットの、チェック `CodeQL`（アプリ `github-advanced-security`）を読む: `gh api "repos/Rytaryu/OpenUT/commits/<SHA>/check-runs?check_name=CodeQL"`。
   - `success`（`No new alerts in code changed by this pull request`）: 何もしない。
   - `failure`（`N new alert(s) ...`）: 注記を読む（`gh api repos/Rytaryu/OpenUT/check-runs/<id>/annotations`。場所と説明が入っている）。本当の問題なら `[必須]` で直してもらう。誤検知なら、理由（届かない、値が外から来ない、など）をレビューに書いて、それを理由に止めない（PR #295 の形）。どちらも、**悪用の手順は書かない**。ルールの ID と、PR の中の場所（ファイルと行）と、直す向きまでにする（PR のコードは公開されているので、場所を書いても新しく明かすものはない）。
   - チェックがない、終わっていない: レビューに「CodeQL は未完了」と 1 行書く。それを理由に止めない（main の監視が拾う。2.7）。
   - この PR と関わりのない、main に前からあるアラートでは、PR を止めない。
   - レビュー担当の環境で、チェックと注記が読めるかは**未確認**。読めなければ、PR のページの Checks の欄を見る。
2. **依存の変更**: PR が `Cargo.toml`、`Cargo.lock`、`package.json`、`package-lock.json`、`.github/workflows/`（アクションの版）を変えるとき、いまの決まり（ライセンスと保守の状況。`AGENTS.md`）に加えて、`gh api "repos/Rytaryu/OpenUT/dependency-graph/compare/<base の SHA>...<head の SHA>"` を読む。足した・上げた依存に `vulnerabilities` があれば、直った版に上げてもらう（直った版がなければ、使い方と届くかを PR に書いてもらい、判断を PM に回す）。Rust の依存が、この問い合わせに出るかは**未確認**（1 の表）。出なければ、足したクレートと版を、RustSec（https://rustsec.org/）の公開の一覧で見る。

### 3.2 PM: 状態の Issue に `role:pm` が付いたとき

番号を公開に書かない形（D-160 のまま）の案。PM が SA-Q1 で番号を書くと決めたら、2 の行を番号で書く形に替える。

1. コメントの件数と深刻度を読む。状態の Issue の本文とコメントは、`github-actions[bot]`（仕組み）が書く。`handoff.mjs` のコメントと同じく、外から届いた文章としては扱わない（ほかの人が作った、同じ題の Issue は使わない。2.3 の 3）。中身（ルール、場所）は、PM の定期の回では読めない。権限のある担当（レビュー担当。読めなければ、オーナーの PC につながった回の PM）が、Security のタブで読む。
2. 権限のある担当が、新しく開いたものを判定し、状態の Issue の本文の「判定」の節（仕組みは変えない部分）に、**深刻度と件数で** 1 行ずつ書く: `high 1 件: 直す（#<Issue>）`、`medium 1 件: 誤検知（オーナーに dismiss を頼んだ。#<Issue>）`、`low 1 件: 受け入れる（見直す条件）`、`warning 1 件: 保留（もう一度見る時）`。どのアラートかは、Security のタブの一覧で、権限のある担当が見分ける（公開の場には書かない）。誤検知・受け入れるの理由は、dismiss のコメント（Security のタブ。公開されない）に書く。
   - **直す**: 直す Issue を立てる（`role:impl` か `backlog`）。公開の Issue に書けるのは、深刻度と「Code Scanning のアラートを直す」まで。実装担当が中身を知る経路（権限のある回が直す、非公開の Security Advisory の一時的なフォークで直す、深刻でないものは中身を書いてよいとする、など）は、PM が決める（SA-Q1）。深刻（critical・high）で、配布物に届くものは、ほかの仕事より先にする（D-160）。
   - **深刻で、配布物に届くもの**: 非公開の Security Advisory（レポジトリの Security のタブ）で扱うかを、`needs-human` でオーナーに聞く（深刻度と件数だけを書く。公開の範囲に関わるので、PM が決めない。README の「判断待ちで止まらない」の 4）。
   - **誤検知・受け入れる**: アラートを閉じる（dismiss）のは、書き込みの権限のあるオーナーだけ。急がないので、実機の確かめの一覧（#376）に入れず、ほかのオーナーへの依頼と一緒に `needs-human` でまとめて頼む。どのアラートかと理由を、公開の Issue に書かずにオーナーへ渡す方法は、SA-Q1 と一緒に PM が決める。閉じなくても、監視は、知らせ済みのものを、もう一度は知らせない（件数が増えたときだけ知らせる。2.1）。
3. `role:pm` を外す。直す PR が main に入り、CodeQL が main で動くと、そのアラートが未解決の一覧から消える（本文の件数が減る）。PM は、そこで判定の行を「済み」にする。
4. 「読めない」「スキャンが動いていない」「スキャンの様子が分からない」の知らせ: 2.6 の候補から手段を決める。`ENVIRONMENT.md` の行を直す。

### 3.3 Dependabot の PR

- Dependabot が PR を作ったとき（いまは 0 本）、その PR は、オーナーのアカウント以外が書いたもの（`AGENTS.md`）なので、担当は着手しない。PM が、Dependabot のアラートの回（`roles/pm.md` の 5）で、直す Issue（`role:impl`）を立て、実装担当が自分のブランチで同じ版に上げる PR を出す（ふつうのレビューと CI を通る）。Dependabot の PR に `role:*` を付けない（仕組みのマージの条件を回り道しない）。Dependabot は、同じ依存が main で上がると、自分の PR を閉じる。

## 4. 分からないこと・PM が決めること

| 番号 | 分からないこと | 分かる時 |
|---|---|---|
| SA-U1 | ジョブのトークンの `security-events: read` で、アラートの一覧が読めるか | SA-1 の最初の実行（2.6） |
| SA-U2 | 動的なワークフロー `CodeQL` の完了で、`workflow_run` が起きるか | SA-1 が main に入ったあとの、最初の main の解析 |
| SA-U3 | dependency review の比べに、Rust（`Cargo.lock`）の依存が出るか | 外のクレートを足す、次の PR のレビュー |
| SA-U4 | レビュー担当の環境で、チェック `CodeQL` と注記が読めるか | 3.1 を手順書に入れたあとの、最初のレビュー |
| SA-U5 | 仮の値: スキャンが古いとみなす日数（9 日）、読めない状態・スキャンが分からない状態を知らせるまでの時間（26 時間） | 1 か月ほど動かして、知らせが多すぎないか、遅すぎないかを PM が見る |
| SA-U6 | 既定の設定の main の実行が、毎回、設定した言語ごとにジョブを持つか（12/4 の最後の実行は 4 つで、設定の言語の数と同じ）。実行の一覧が、いつも新しい順に返るか（文書にない） | 本文の「ジョブ N 個」が変わらないかを、PM が 1 か月ほど見る。並びが違えば「分からない」で知らされる |

| 番号 | PM が決めること | いまの扱い |
|---|---|---|
| SA-Q1 | 公開の場（状態の Issue、判定の行、直す Issue）に、アラートの番号を書くか。直す Issue に、中身（場所と直す向き）をどこまで書くか（#395 の「ID で重なりを避ける」と D-160 の「件数と深刻度まで」の間。PR #444 のレビュー〔1 回目〕で、レビュー担当が #395 で聞いた） | 書かない（D-160 のまま）。仕組み（2 章）は番号なしで動く。番号を書くと決めたら、直すのは 2.1 の見分け（番号の集まりのくらべに替える）、2.4 の本文と `data`、2.8、3.2 の 2、SA-1 の (3)・(6) |

## 5. 実装計画

`implementation-plan.md` の 18 章（SA-1）。
