# セキュリティのアラートの監視（security-alerts）

GitHub の Code Scanning のアラートを、仕組み（GitHub Actions）が数えて、増えたときに PM に知らせる形の設計。あわせて、PR のレビューで Code Scanning の指摘と依存の変更を見るときに読むもの、PM がアラートを片づけるときの流れの案を書く。アプリではなく、開発の道具。最終更新: 2026-12-04（#395。最初の版）。

## 0. 決まっていること

- **D-160**（#395 の PM のコメント。12/3）: Dependabot の未解決のアラートは、PM が毎回の回で読む（`roles/pm.md` の 5）。Code Scanning のアラートは、PM の回の権限では読めない（403）ので、仕組み（`security-events: read`）で main の未解決の件数を読み、増えたときに `role:pm` の Issue で知らせる。**公開の Issue に書くのは、件数と深刻度まで**（直っていない指摘の中身を書かない）。中身は、権限のある担当（レビュー担当。権限がなければ、オーナーの PC につながった回の PM）が読む。深刻なアラートが出たら、PM が順番を上げる。
- #395 の範囲: 読めないこと・スキャンが動いていないことを「アラートなし」と区別する。アラートの番号で重なりを避ける。誤検知は理由を記録し、警告を消すことを目的にしない。アラートの一括の dismiss と、無条件の自動マージはしない。Secret Scanning は対象外（既存の検査は止めない）。
- 共通の決まり: `docs/project/PAUSED` があるあいだは何もしない。PR のコードを動かさない（既定のブランチのスクリプトだけを動かす。`handoff.yml` と同じ）。秘密の値を使わない（ジョブのトークンだけ）。

## 1. いまの状態（12/4 3:00 JST に設計担当が読んだ）

| 対象 | 状態 | 読み方 |
|---|---|---|
| Code Scanning の設定 | 既定の設定（default setup）。`state: configured`、言語は actions・csharp・javascript-typescript・rust、`query_suite: default`、`schedule: weekly`（12/2 16:42 JST に更新） | `GET /repos/Rytaryu/OpenUT/code-scanning/default-setup`（設計担当のセッションの権限で 200） |
| Code Scanning の解析のワークフロー | 動的なワークフロー `CodeQL`（`dynamic/github-code-scanning/codeql`）。main へのプッシュと PR のたびに動き、成功している。チェックの名前は `Analyze (rust)` など | `GET /repos/Rytaryu/OpenUT/actions/workflows`、`actions/runs?event=dynamic` |
| PR ごとの結果 | アプリ `github-advanced-security` のチェック `CodeQL` が、PR の最新のコミットに付く。新しいアラートがなければ `success`（題は `No new alerts in code changed by this pull request`）。PR #295 では `failure`（題は `1 new alert including 1 high severity security vulnerability`、注記 1 件） | `GET /repos/Rytaryu/OpenUT/commits/<SHA>/check-runs?check_name=CodeQL`（設計担当のセッションの権限で読めた） |
| main の未解決のアラート | **読めない**（`Resource not accessible by integration`、403）。設計担当のセッションも、PM の回と同じ | `GET /repos/Rytaryu/OpenUT/code-scanning/alerts` |
| 依存の変更の比べ（dependency review） | 読める（200）。12/3 の `Cargo.lock` の変更（ワークスペースの中のクレートを 1 つ足しただけ）では空の配列だった。外のクレートを足した変更で、Rust の依存が出るかは**未確認** | `GET /repos/Rytaryu/OpenUT/dependency-graph/compare/<base>...<head>` |
| Dependabot の更新の PR | これまで 0 本（Dependabot の作った PR はない）。動的なワークフロー `Dependency Graph` は動いている | `GET /repos/Rytaryu/OpenUT/pulls?state=all` |

### 1.1 権限（GitHub の公式の文書。12/4 に設計担当が読んだ）

- アラートの一覧（`GET /repos/{owner}/{repo}/code-scanning/alerts`）と解析の一覧（`.../code-scanning/analyses`）に要る GitHub App の権限は、どちらも「Code scanning alerts」の read（https://docs.github.com/en/rest/authentication/permissions-required-for-github-apps）。
- ワークフローのジョブのトークン（`GITHUB_TOKEN`）では、`permissions` の `security-events` が「Work with GitHub code scanning alerts」。Dependabot のアラートは別の `vulnerability-alerts`（read だけ）（https://docs.github.com/en/actions/reference/workflows-and-actions/workflow-syntax の `permissions`）。
- アラートの一覧の問い合わせ: `state`（`open` など）、`ref`（`refs/heads/<ブランチ>`。省くと既定のブランチ）、`per_page`（最大 100）、`page`。403 は「GitHub Advanced Security が有効でない」、404 と 503 もある（https://docs.github.com/en/rest/code-scanning/code-scanning）。
- アラートの深刻度は 2 つの欄: `rule.security_severity_level`（`low`・`medium`・`high`・`critical`。セキュリティのルールだけ）と `rule.severity`（`none`・`note`・`warning`・`error`）。
- `code_scanning_alert` は、ワークフローを起こすイベントにない（https://docs.github.com/en/actions/reference/workflows-and-actions/events-that-trigger-workflows）。`workflow_run` は、ワークフローのファイルが既定のブランチにあるときだけ起きる。動的なワークフロー（`CodeQL`）の完了で `workflow_run` が起きるかは、文書に書かれていない（**未確認**）。`schedule` は、混んでいると遅れたり落ちたりする。
- **確かめていないこと**: ジョブのトークンに `security-events: read` を付けて、このレポジトリのアラートの一覧が 200 で読めるか（文書の権限の表からは読める見込み。SA-1 の最初の実行で分かる。2.6）。

## 2. Code Scanning の監視（SA-1）

### 2.1 全体の流れ

```
6 時間ごと（schedule） ──────────────────┐
CodeQL の完了（workflow_run。未確認） ───┼─> security-alerts.yml（同時に 1 つだけ）
監視のファイルが main に入った時 ────────┤      1. PAUSED を見る
手で起こす（workflow_dispatch） ─────────┘      2. main の未解決のアラートを、全部のページ読む
                                                3. main の解析の一覧を読む（スキャンが動いているか）
                                                4. 状態の Issue の本文から、前回の状態を読む
                                                5. くらべて、本文を書き換え、要るときだけ
                                                   コメントと role:pm を付ける
```

- 状態は、**1 つの Issue（状態の Issue）の本文**に置く。仕組みが本文を書き換え、知らせるときはコメントを書いて `role:pm` を付ける。Issue を知らせのたびに立てない（重なりを避け、PM がいつでも 1 か所で、いまの件数を見られるようにする）。
- 新しいアラートの見分けは、**前回に読めた未解決の番号の集まりとのくらべ**で行う。今回の未解決のうち、前回の集まりにない番号が「新しい」。閉じたあと開き直されたアラート（reopened）は、前回の未解決の集まりにないので、新しいものと同じに数える（#395 の「新規・再オープン」）。件数だけのくらべにしないのは、1 件が直って 1 件が増えたときに、件数が変わらず見落とすため。
- 初めて読めた回は、前回の集まりが空なので、いまの未解決をすべて「新しい」として知らせる（#395 の「初回に既存分も取り込む」）。

### 2.2 ワークフロー（`.github/workflows/security-alerts.yml`）

- **起こすもの**:
  - `schedule`: 6 時間ごと（`'37 3,9,15,21 * * *'`。12:37 JST の回が、PM の 13:07 の回の前に入る）。`handoff.yml` の 1 時間ごとの見直しは、まばらにしか動いていない（`ENVIRONMENT.md`）ので、1 日に 1 回は動くように、回数を多めにする。
  - `workflow_run`: `workflows: [CodeQL]`、`types: [completed]`。ジョブの条件で、`github.event.workflow_run.head_branch == 'main'` の回だけにする（動的なワークフローの実行は、PR の回も main の回も `event` が `dynamic` で、PR の回の `head_branch` は `refs/pull/<番号>/head`。12/4 の実行の一覧）。動的なワークフローで起きるかは未確認（1.1）。起きなくても、`schedule` で 6 時間以内に拾う。
  - `push`: `branches: [main]`、`paths` に `.github/workflows/security-alerts.yml` と `.github/scripts/security-alerts*.mjs`。監視のファイルが main に入ったら、すぐ 1 回動いて、読めるかが分かる（2.6）。
  - `workflow_dispatch`: 入力 `dry_run`（既定 `false`）。`true` のときは、読むだけで、Issue を書かない（行うことをログに出す）。
- **権限**（ジョブに付ける。いちばん小さく）: `contents: read`（スクリプトを取り出す）、`security-events: read`（アラートと解析を読む）、`issues: write`（状態の Issue を書く）。ほかは付けない（`vulnerability-alerts` も付けない。2.7）。
- **同時に 1 つ**: `concurrency: { group: security-alerts, cancel-in-progress: false }`（ジョブに付ける）。
- **手順**: `actions/checkout@v7`（`ref` は既定のブランチ、`sparse-checkout` は `.github/scripts` と `docs/project`。PAUSED を見るため）、`actions/setup-node@v7`（Node 22）、`node .github/scripts/security-alerts.mjs`。環境変数は `GITHUB_TOKEN`、`REPO`、`DRY_RUN`。外部のパッケージを足さない（Node 22 の標準ライブラリだけ。`handoff.mjs` と同じ）。使うアクションは、いまのワークフローと同じ `actions/*` の版だけ。
- **ログ**: Actions のログは公開される。ログに出すのは、件数、深刻度ごとの数、番号、HTTP の状態、時刻だけ。アラートのルール、説明、場所（ファイルと行）、メッセージは、ログにも Issue にも出さない（2.4）。

### 2.3 読むもの

1. **未解決のアラート**: `GET /repos/{repo}/code-scanning/alerts?state=open&ref=refs/heads/main&per_page=100&page=N`。`page=1` から、返った件数が 100 より少なくなるまで読む（`--paginate` や `Link` の見出しに頼らない。どの担当の手順とも同じ）。ツールで絞らない（CodeQL のほかのツールが足されても数える）。10 ページ（1000 件）を超えたら、読めなかったことにする（理由「多すぎる」）。使う欄は、`number`、`rule.security_severity_level`、`rule.severity` だけ。
2. **解析の一覧**: `GET /repos/{repo}/code-scanning/analyses?ref=refs/heads/main&per_page=100`（1 ページだけ）。使う欄は、`category`、`created_at`、`error`（空でなければ失敗）だけ。
3. **状態の Issue**: 本文に、印 `<!-- openut-code-scanning:state -->` があり、作った人が `github-actions[bot]` の Issue（開いているものだけ）。2 つ以上あれば、いちばん古いものを使い、ほかはさわらない（ログに 1 行）。なければ、書く回で作る（2.5）。Issue の一覧は `GET /repos/{repo}/issues?state=open&creator=github-actions%5Bbot%5D&per_page=100&page=N` を読み、本文の印で見分ける。

**読めなかったときの見分け**（「アラートなし」にしない）:

| 何が起きたか | 区分 | 前回の状態 |
|---|---|---|
| アラートの一覧が 403（権限がない、Advanced Security が有効でない） | 読めない（権限） | 変えない |
| アラートの一覧が 404 | 読めない（見つからない。Code Scanning が切られた見込み） | 変えない |
| アラートの一覧が 5xx、通信の失敗、時間切れ、JSON でない、配列でない | 読めない（一時） | 変えない |
| 1000 件を超えた | 読めない（多すぎる） | 変えない |
| アラートの一覧は読めたが、解析の一覧が読めない | 件数は使う。スキャンの様子は「分からない」 | 未解決の集まりは更新する |
| 解析の一覧が空、最後の解析が 9 日（仮）より古い分類がある、最後の解析の `error` が空でない分類がある | スキャンが動いていない（分類の名前と、最後の時刻） | 未解決の集まりは更新する（ただし本文に「スキャンが動いていないので、0 件でも安全とは言えない」と書く） |

- 9 日（`STALE_SCAN_DAYS`。仮）: 既定の設定の定期のスキャンは 1 週間ごと（`schedule: weekly`）で、main へのプッシュでも動く。1 週間に 2 日の余裕を足した。分類ごとに、最後の解析の時刻で見る。
- 分類は、解析の一覧に出たもの（`/language:rust` など）をそのまま使う。言語の一覧（`default-setup`）は「Administration」の権限が要るので読まない。

### 2.4 状態の Issue の中身

- **題**: `Code Scanning のアラート（仕組みが数える）`。ラベルは、ふだんは付けない（だれの番でもない）。知らせるときに `role:pm`。
- **本文**（仕組みが書くのは、2 つの印のあいだだけ。そのあとの部分は、PM が判定を書く場所で、仕組みは変えない）:

```
<!-- openut-code-scanning:state -->
Code Scanning の main の未解決のアラートを、仕組み（`.github/workflows/security-alerts.yml`）が数えて、この部分を書き換えます。アラートの中身（ルール、場所、説明）は、ここにも Actions のログにも書きません。中身は、権限のある人が Security のタブで読みます（D-160）。

- 最後に読めた時刻: 2026-12-04 12:37 JST
- main の未解決: 3 件（critical 0、high 1、medium 1、low 0、そのほか 1）
- 番号: 12（high）、14（medium）、15（warning）
- 前回から閉じた番号: なし
- スキャン: 動いている（最後の解析: /language:rust 12/04 03:02 JST、/language:actions 12/04 03:01 JST、…）
- 読めなかった回: なし

<!-- openut-code-scanning:data {"v":1,"open":[12,14,15],"lastOk":"2026-12-04T03:37:12Z","failSince":null,"failNotified":false,"scanNotified":false} -->
<!-- openut-code-scanning:end -->

## 判定（PM が書く。仕組みは変えない）
```

- 深刻度の数え方: `rule.security_severity_level` があれば、その値（critical・high・medium・low）。なければ「そのほか」（`rule.severity` の値を番号の横に書く。`error`・`warning`・`note`・`none`）。
- **書かないもの**: ルールの ID と名前、説明、ファイルと行、メッセージ、コードの抜き出し、修正の案。アラートの番号は書く（重なりを避けるのと、権限のある人が `security/code-scanning/<番号>` を開くのに要る。番号からは、中身は分からない）。
- `data` の行は、仕組みが次の回にくらべるためのもの。読めない・壊れているとき（JSON でない、`v` が違う、`open` が数の配列でない）は、前回の状態がないものとして扱う（すべてを新しいとして知らせる。見落とすより、多めに知らせる側）。
- 本文を書き換えるのは、書く中身（`data` の行を含む）が前と違うときだけ。書く直前に本文を読み直し、2 つの印のあいだだけを差し替える（PM が同じときに判定を書いても消さない）。

### 2.5 知らせる時（コメントと `role:pm`）

知らせるのは、次の 3 つのときだけ。どれも、状態の Issue にコメントを 1 つ書き、`role:pm` を付ける（ほかの `role:*` が付いていれば外す。状態の Issue は PM のもの）。1 回の実行で、コメントは多くても 1 つ（当てはまるものを 1 つのコメントにまとめる）。

1. **新しいアラート**: 今回の未解決に、前回の集まりにない番号がある。
   - コメント: 「新しい未解決のアラートが 2 件あります（high 1、medium 1。番号 14、15）。main の未解決は、合わせて 3 件です。中身は Security のタブで読んでください。」。新しいものに critical か high があれば、1 行目を「深刻なアラート（critical・high）が増えました」にする（D-160 の「順番を上げる」の手がかり）。
2. **読めない状態が続く**: 読めない回が、最後に読めた時刻から 26 時間（`READ_FAIL_NOTIFY_HOURS`。仮。6 時間ごとの回の 4 回ぶんと余裕）を超えて続いた。または、**一度も読めたことがない**（状態の Issue がない、`lastOk` がない）回で読めなかった（最初の実行での権限の問題を、すぐ知らせるため）。
   - コメント: 「Code Scanning のアラートを読めません（HTTP 403。権限がない見込み）。この間のアラートは、0 件ではなく、分かりません。」。区分（2.3 の表）と、最初に読めなかった時刻を書く。
   - 同じ読めない続きでは、1 回だけ知らせる（`failNotified`）。読めたら、`failSince` と `failNotified` を戻し、本文の「読めなかった回」を「なし」にする（読めるようになったことは、コメントしない）。
3. **スキャンが動いていない**: 2.3 の表の「スキャンが動いていない」に、新しく当たった（前回は当たっていなかった）。
   - コメント: 「Code Scanning のスキャンが動いていない見込みです（/language:rust の最後の解析が 12 日前）。未解決の件数が少なく見えている恐れがあります。」。同じ続きでは 1 回だけ（`scanNotified`）。
- 知らせないもの: アラートが閉じた（直った、dismiss された）。件数が減った。何も変わらない。読めない回が 26 時間より短い（本文の「読めなかった回」だけを直す）。
- コメントの最後の行は `— Code Scanning の監視（GitHub Actions。docs/design/security-alerts.md）`。
- 状態の Issue がないときは、読めた回でも読めなかった回でも、作ってから書く（`dry_run` を除く）。
- `dry_run` のときは、作る・書き換える・コメントする・ラベルを付ける、をせずに、行うことをログに出す（中身は 2.2 のログの決まりのとおり）。
- ジョブの結果: 読めなかった回は、Issue を書き終えたあとに、ジョブを失敗で終える（Actions の一覧で赤く見える）。読めた回は成功（アラートがあっても成功。アラートの有無で CI を止めない）。

### 2.6 最初の実行（読めるかの確かめ）

- SA-1 が main に入ると、`push` の起こすもので 1 回動く。
  - 読めた → 状態の Issue ができ、いまの未解決が「新しい」として `role:pm` で知らされる（0 件なら、知らせない。本文だけ）。PM は、`ENVIRONMENT.md` に「Code Scanning の監視（`security-alerts.yml`）: 動作確認済み」を足す。
  - 403 で読めない → 状態の Issue ができ、2.5 の 2 で `role:pm` に知らされる。PM は、README の 8 章の「頼む前に確かめる」を済ませてから、手段を決める。候補: (a) オーナーに、Security のタブで Code Scanning が有効のままかの確認を頼む（403 は「Advanced Security が有効でない」ときにも返る。1.1。状態の確認で、設定のやり直しは頼まない）。(b) 読むためだけの GitHub App（「Code scanning alerts」の read だけ）を作り、その鍵でトークンを作る（`openut-docs` と同じやり方。`docs-agent.md`）。(c) 監視をやめ、オーナーの PC につながった PM の回で Security のタブを見る（いまの形のまま）。どれを採るかは PM が決める（費用がかからず、オーナーの作業が少ない順に見る）。
- `workflow_run` が動的なワークフローで起きるかは、main へのマージのあと、CodeQL の完了から数分のうちに `security-alerts` の実行があるかで分かる（Actions の一覧の `event=workflow_run`）。起きなければ、`workflow_run` を外す追補を出すか、そのままにする（害はない）。

### 2.7 作らないもの

- **Issue を、アラートごとに立てる仕組み**: 中身を書けない Issue が増えるだけで、片づけるには、結局、権限のある人の判定が要る。仕組みは 1 つの Issue で知らせ、直す Issue は PM が判定のあとに立てる（3.2）。
- **アラートの dismiss、PR の自動の作成や修正**: 書き込みの権限（`security-events: write`）を付けない。#395 の「一括の dismiss をしない」「警告を消すこと自体を目的にしない」。
- **PR のマージを、Code Scanning の結果で止める仕組み**（`handoff.mjs` の条件に足すこと）: 誤検知の判断に根拠が要り（PR #295）、機械では決められない。PR の結果はレビュー担当が見て（3.1）、取りこぼしは main の監視が 6 時間以内に拾う。取りこぼしが続くようなら、PM が、`handoff.mjs` の条件に「チェック `CodeQL` が `failure` の PR は、オーナーの `マージの条件を確認: OK` がなければマージしない」を足す追補を頼む。
- **Dependabot のアラートの監視**: PM の回が読める（D-160）。仕組みに `vulnerability-alerts: read` を足せば同じ Issue で数えられるが、いまは要らない。PM の回が読めなくなったら、同じ形で足す（2.3 の読み方と 2.5 の知らせ方を、別の印の部分で行う）。
- **Secret Scanning**: #395 の範囲の外。

### 2.8 危険と戻し方

- 起こりうること: 状態の Issue に、知らせのコメントが多く付く（読めない状態が、直ったり戻ったりを繰り返す）。戻し方: ワークフローを Actions の画面で止める（`Disable workflow`。オーナーか PM）か、`docs/project/PAUSED` を置く。
- 公開の範囲: 状態の Issue と Actions のログには、件数、深刻度、番号、時刻、HTTP の状態、分類の名前（言語）だけが出る。これは D-160 の「件数と深刻度まで」に、番号と分類を足したもの（番号は 2.4、分類は 2.3 のスキャンの様子のため。どちらも、アラートの中身を表さない）。テストで確かめる（SA-1 の受け入れ条件の (6)）。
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

1. コメントの件数と番号を読む。状態の Issue の本文とコメントは、`github-actions[bot]`（仕組み）が書く。`handoff.mjs` のコメントと同じく、外から届いた文章としては扱わない（ほかの人が作った、同じ題の Issue は使わない。2.3 の 3）。中身（ルール、場所）は、PM の定期の回では読めない。権限のある担当（レビュー担当。読めなければ、オーナーの PC につながった回の PM）が、Security のタブで読む。
2. 番号ごとに判定し、状態の Issue の本文の「判定」の節（仕組みは変えない部分）に、1 行ずつ書く: `#<番号>: 直す（#<Issue>）`、`#<番号>: 誤検知（理由を 1 行。悪用の手順は書かない）`、`#<番号>: 受け入れる（理由と、見直す条件）`、`#<番号>: 保留（理由と、もう一度見る時）`。
   - **直す**: 直す Issue を立てる（`role:impl` か `backlog`）。題と本文に、アラートの番号と、直す向きだけを書く（中身は Security のタブ）。深刻（critical・high）で、配布物に届くものは、ほかの仕事より先にする（D-160）。
   - **中身を書かないと直す Issue にできないもの**（深刻で、配布物に届き、直す向きを書くだけで弱点が分かるもの）: 公開の Issue にしない。非公開の Security Advisory（レポジトリの Security のタブ）で扱うかを、`needs-human` でオーナーに聞く（番号と深刻度だけを書く。公開の範囲に関わるので、PM が決めない。README の「判断待ちで止まらない」の 4）。
   - **誤検知・受け入れる**: アラートを閉じる（dismiss）のは、書き込みの権限のあるオーナーだけ。急がないので、実機の確かめの一覧（#376）に入れず、ほかのオーナーへの依頼と一緒に `needs-human` でまとめて頼む（理由の文も渡す）。閉じなくても、監視は、前回にあった番号を、もう一度は知らせない。
3. `role:pm` を外す。直す PR が main に入り、CodeQL が main で動くと、その番号が未解決の一覧から消える（監視の本文の「前回から閉じた番号」に出る）。PM は、そこで判定の行を「済み」にする。
4. 「読めない」「スキャンが動いていない」の知らせ: 2.6 の候補から手段を決める。`ENVIRONMENT.md` の行を直す。

### 3.3 Dependabot の PR

- Dependabot が PR を作ったとき（いまは 0 本）、その PR は、オーナーのアカウント以外が書いたもの（`AGENTS.md`）なので、担当は着手しない。PM が、Dependabot のアラートの回（`roles/pm.md` の 5）で、直す Issue（`role:impl`）を立て、実装担当が自分のブランチで同じ版に上げる PR を出す（ふつうのレビューと CI を通る）。Dependabot の PR に `role:*` を付けない（仕組みのマージの条件を回り道しない）。Dependabot は、同じ依存が main で上がると、自分の PR を閉じる。

## 4. 分からないこと

| 番号 | 分からないこと | 分かる時 |
|---|---|---|
| SA-U1 | ジョブのトークンの `security-events: read` で、アラートの一覧が読めるか | SA-1 の最初の実行（2.6） |
| SA-U2 | 動的なワークフロー `CodeQL` の完了で、`workflow_run` が起きるか | SA-1 が main に入ったあとの、最初の main の解析 |
| SA-U3 | dependency review の比べに、Rust（`Cargo.lock`）の依存が出るか | 外のクレートを足す、次の PR のレビュー |
| SA-U4 | レビュー担当の環境で、チェック `CodeQL` と注記が読めるか | 3.1 を手順書に入れたあとの、最初のレビュー |
| SA-U5 | 仮の値: スキャンが古いとみなす日数（9 日）、読めない状態を知らせるまでの時間（26 時間） | 1 か月ほど動かして、知らせが多すぎないか、遅すぎないかを PM が見る |

## 5. 実装計画

`implementation-plan.md` の 18 章（SA-1）。
