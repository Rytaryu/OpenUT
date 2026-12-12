# 必須検査と補助検査

PR の受け渡しとマージには最新コミットの CI、Windows build、CodeQL の成功が必要です。`handoff.yml` は `pr-checks.mjs` で結果を独立に確認します。実装担当による成功の報告や補助検査の成功だけでは必須検査の代わりになりません。担当者の手順は `docs/project/roles/README.md` の 6 章にあります。

## 検査の分類と理由

| 区分 | 検査と実行場所 | 残す理由 |
|---|---|---|
| 必須 | `ci.yml` の `verify (ubuntu-latest)` と `verify (windows-latest)`。`verify.sh` で Rust の整形、Clippy、ワークスペースのテストを実行する | コンパイルエラー、実装の不具合、OS による動作の違いを検出する。両 OS の検査が必要 |
| 必須 | Windows の既定の実行ファイル一式の `cargo check` と、実際の Inno パーサーで行う引数のテスト | 配布する実行ファイルとインストーラーの引数を確認する。全ターゲットのテストだけでは実際の Inno パーサーを検証できない |
| 必須 | Windows CI の `OPENUT_VERIFY_UI_LAYOUT=1` による Rust の UI レイアウトテスト | 日本語の表示、文字の重なり、部品の配置を確認する。PNG の生成に依存せず、通常の CI で失敗を検出する |
| 必須 | `ci.yml` の `hand-off scripts`。`.github/scripts/` と `tools/handoff-events/` のテスト | 公開レポジトリの投稿の扱い、担当の受け渡し、マージ条件、main の障害処理、配布物の検査を確認する。誤った受け渡しやマージを防ぐ |
| 必須 | `release checksum (ubuntu-latest)` と `release checksum (windows-latest)` | バイナリから生成したチェックサムと GNU 形式のマーカーを両 OS で検証する。Windows 固有の改行やバイナリの扱いも対象とする |
| 必須 | `build.yml` の `build (windows-latest)` | 実際の Windows 実行ファイル、SteamVR ドライバー DLL、ライセンス一式、インストーラーを組み立てて動作を確認する。CI の `cargo check` だけでは配布物の欠落を検出できない |
| 必須 | GitHub の CodeQL default setup。`actions`、`javascript-typescript`、`rust` の解析、`CodeQL` の検出結果、解析データのアップロード、PR の未解決アラート | 解析ジョブの成功だけでなく、対象コミットの解析結果が保存され、未解決の問題がないことを確認する |
| 補助 | `ui-previews.yml` の `capture-egui.test.mjs`、egui のキャプチャ、PNG の生成とアップロード | 人が UI を確認するための画像を作る。アプリの実装と Rust のレイアウト検査は必須検査で確認できるため、PNG 用の処理の失敗では受け渡しやマージを停止しない |
| 重複を削除 | `hand-off scripts` 内の Linux の `release-checksum.test.mjs` | 同じ CI の専用ジョブで Linux と Windows の両方を検証する。専用ジョブを残し、Linux で同じテストを二重に実行する部分だけを除く |

`package-ui-probe-licenses.test.mjs` は名前に `ui-probe` を含みますが、実際の配布物に使う `package-licenses.mjs` のテストです。ライセンスの収集と欠落の検出を確認するため、必須検査に残しています。

`release.yml` はタグから配布物を作り、チェックサムや来歴証明とともに公開する別の処理です。PR の CI とは起動条件と成果物が異なるため、上の重複削除の対象にはしていません。main の開発用配布物は `build.yml` で作成し、PR の実行ではアップロードしません。

## スクリプトのテストを追加するとき

`check-script-tests.mjs` は `.github/scripts/` と `tools/handoff-events/` の直下にある `*.test.mjs` を毎回列挙します。新しいテストは既定で必須検査に入ります。必須テストの名前を列挙したリストを更新する手順はありません。対象ディレクトリーを読み取れない場合や、実行する必須テストが 0 件の場合は失敗します。

ローカルでは次のコマンドを実行します。Rust の検査に加え、チェックサムを含む必須スクリプトのテストを 1 回ずつ実行します。Node.js がない場合はスクリプトのテストを省略した旨を表示し、CI の専用ジョブで検証します。

```bash
bash .github/scripts/verify.sh
```

CI の `hand-off scripts` は次のコマンドです。専用ジョブが実行するチェックサムのテストだけを追加で除外します。

```bash
node .github/scripts/check-script-tests.mjs --profile ci
```

両方のコマンドで除外する補助テストは `capture-egui.test.mjs` だけです。`Windows UI previews` を手動で実行すると、このテストに成功してから PNG を生成します。補助テスト自体を実行しなくなるわけではありません。単独では次のコマンドで確認できます。

```bash
node --test .github/scripts/capture-egui.test.mjs
```

必須テストが失敗した場合は、`check-script-tests.mjs` と `verify.sh` のどちらも失敗を返します。補助テストを失敗させた状態で必須検査が成功することと、新しく追加した必須テストの失敗が両プロファイルで失敗として扱われることを `check-script-tests.test.mjs` で確認しています。

## 基盤の一時障害

main の定期 CI の初回が `startup_failure` で終わり、同じコミットで CI が成功した記録がある場合に限り、失敗したジョブを 1 回だけ再実行します。通常のテスト失敗、タイムアウト、API の読取失敗はこの条件に含みません。エラーメッセージの文字列から一時障害を推測しません。

再実行の前に、現在の main の SHA を指す専用ブランチの ref を GitHub に作成します。名前は `refs/heads/automation/main-retry/<base64url-workflow>/<run-id>-attempt-1` です。この ref の作成に成功し、応答の名前と SHA の一致を確認できた処理だけが `rerun-failed-jobs` を要求します。同じ実行を別の処理が同時に確認した場合や、古い一覧を再取得した場合も、既存の ref を使って追加の再実行を要求することはありません。

ref の作成や読み取りに失敗した場合、応答が不明な場合、名前や SHA が一致しない場合は、通常の障害処理で記録します。再実行の権限を確認できないまま保留し続けたり、成功と扱ったりしません。この ref は古い情報による再実行を防ぐため残します。タグやリリースは作成せず、main にも書き込みません。

再実行を要求しただけでは成功と扱いません。同じコミットの必須ジョブが実際に成功するまでマージを保留します。再実行が失敗した場合や結果を確認できない場合は通常の障害処理を続けます。main の障害からの回復には、現在の main の CI と Windows build の成功に加え、記録した失敗が回復したことの確認も必要です。PR の検査も最新コミットの必須ジョブの結果で判定し、補助ワークフローの結果を混ぜません。
